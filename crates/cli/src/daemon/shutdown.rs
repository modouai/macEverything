//! 收尾路径与终止信号。`shutdown_persist` 是 `stop` 请求与 SIGTERM/SIGINT 共用
//! 的收尾序列:等在途重扫 → 最终落盘 → 成功则清会话标记 → 删 socket。
use super::{
    acquire_rescan_blocking, persist_final, session, spawn_guarded, EngineState, LockRecover,
};
use client::DaemonPaths;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// 终止标志:信号处理器置位,监视线程消费。
static TERMINATE_REQUESTED: AtomicBool = AtomicBool::new(false);

/// 触发终止的信号号(用于日志;0 表示尚未收到)。
static TERMINATE_SIGNAL: AtomicI32 = AtomicI32::new(0);

/// 监视线程的轮询间隔 = 信号到开始收尾的最长延迟。
const TERMINATE_POLL: Duration = Duration::from_millis(200);

/// `stop` 请求在途时等待其退出进程的上限;超时则自行退出(标记保留,下次重扫)。
const WAIT_FOR_STOP_TIMEOUT: Duration = Duration::from_secs(60);

extern "C" fn on_terminate(sig: libc::c_int) {
    // 信号处理器内只做原子写(异步信号安全);先记信号号再置标志,监视线程
    // 读到的 sig 不会为 0。
    TERMINATE_SIGNAL.store(sig, Ordering::SeqCst);
    TERMINATE_REQUESTED.store(true, Ordering::SeqCst);
}

/// 注册 SIGTERM/SIGINT 处理器。
pub(super) fn install_terminate_handlers() {
    // SAFETY:处理器只做原子写;`signal` 的处理器参数按平台约定是整数类型的
    // 函数指针。经 `*const ()` 中转以避免 `function_casts_as_integer` 的
    // 「函数项直接转整数」告警。
    unsafe {
        for sig in [libc::SIGTERM, libc::SIGINT] {
            let handler = on_terminate as *const () as libc::sighandler_t;
            if libc::signal(sig, handler) == libc::SIG_ERR {
                log::warn!("注册终止信号处理器失败({sig} 号):该信号将按默认行为终止进程");
            }
        }
    }
}

/// 监视线程:发现终止标志后走收尾并退出进程。已有 `stop` 请求在途时不重复
/// 动作——落盘由处理 Stop 的线程完成,进程由它退出。
pub(super) fn spawn_terminate_watcher(state: Arc<EngineState>, paths: DaemonPaths) {
    spawn_guarded("terminate-watch", move || {
        let mut waited_on_stop = Duration::ZERO;
        loop {
            match terminate_action(
                TERMINATE_REQUESTED.load(Ordering::SeqCst),
                state.stopping.load(Ordering::SeqCst),
            ) {
                TerminateAction::None => std::thread::sleep(TERMINATE_POLL),
                TerminateAction::WaitForStop => {
                    // Stop 收尾正常会在 persist_final 完成后由处理线程退出进程;
                    // 有界等待防止它卡死时进程永远挂住(SIGKILL 仍可兜底)。
                    if waited_on_stop >= WAIT_FOR_STOP_TIMEOUT {
                        log::error!(
                            "Stop 收尾超过 {}s 未完成,终止进程(会话标记保留)",
                            WAIT_FOR_STOP_TIMEOUT.as_secs()
                        );
                        std::process::exit(1);
                    }
                    std::thread::park_timeout(TERMINATE_POLL);
                    waited_on_stop += TERMINATE_POLL;
                }
                TerminateAction::ShutDown => {
                    // 与 Stop 请求同语义:先置 stopping,消费线程据此走退出排空路径
                    // (shutdown_persist 的前置条件,见其文档)。
                    state.stopping.store(true, Ordering::SeqCst);
                    log::info!(
                        "收到终止信号(sig={}),执行最终落盘后退出",
                        TERMINATE_SIGNAL.load(Ordering::SeqCst)
                    );
                    let (ok, _) = shutdown_persist(&state, &paths);
                    std::process::exit(if ok { 0 } else { 1 });
                }
            }
        }
    });
}

enum TerminateAction {
    None,
    /// 已有 Stop 请求在途:由处理它的线程退出进程。
    WaitForStop,
    ShutDown,
}

fn terminate_action(terminate_flag: bool, stopping: bool) -> TerminateAction {
    if !terminate_flag {
        TerminateAction::None
    } else if stopping {
        TerminateAction::WaitForStop
    } else {
        TerminateAction::ShutDown
    }
}

/// 是否有卷操作在途(mount 前置段/全量扫入;C1 闸门或 mount 深度)。
fn volume_busy(state: &EngineState) -> bool {
    state.volume_op_depth.load(Ordering::SeqCst) > 0
        || state.volume_scan_gate.lock_recover().owner.is_some()
}

/// 收尾序列(`stop` 请求与 SIGTERM/SIGINT 共用),返回(落盘成功, 条目数)。
/// 落盘失败时标记保留:下次启动据此全量重扫。
/// 前置条件:调用方已置 `state.stopping`——消费线程退出时的排空落盘
/// (`if stopping { flush }`)依赖它。
pub(super) fn shutdown_persist(state: &EngineState, paths: &DaemonPaths) -> (bool, u32) {
    // 恢复未完成(启动装载中,或启动触发的全量重扫未完成):不落盘、不清标记。
    // 此刻持锁等待没用——待启动的重扫可能还没抢到 rescan_lock,会被本函数
    // 「先到先得」挤掉。半个启动状态写盘比不写更糟;下次启动靠标记重扫。
    if state.recovery_pending.load(Ordering::SeqCst) {
        log::warn!("恢复未完成即收到收尾请求:保留会话标记,下次启动重扫");
        let _ = std::fs::remove_file(paths.socket());
        return (false, 0);
    }
    // 卷操作在途(mount 前置段或全量扫入):中途落盘会把「半卷」当干净结果并
    // 清标记。运行期挂载的卷不会在下次启动自动重扫(reconcile 只比对 roots
    // 集合),未扫到的文件没有事件可补 → 永久缺失。扫描可能持续数分钟,不等待,
    // 保留标记由下次启动全量重扫。
    if volume_busy(state) {
        log::warn!("卷操作在途即收到收尾请求:保留会话标记,下次启动重扫");
        let _ = std::fs::remove_file(paths.socket());
        return (false, 0);
    }
    // C3:Stop 落盘与重扫串行(rescan_lock → flush_lock,与 degrade_and_rescan
    // 同序)。重扫在途时,新 Base 已按 floor 落盘但窗口事件尚在 rescan_dirty
    // 待重放 / 待合并;此刻 persist_final 可能把「扫描产物 + 超前 applied
    // 水位」写进盘面(或反之),留下重启后无法自愈的缺口。等一整轮重扫(含
    // 重放与最终 flush)结束再落盘。
    let _rescan = acquire_rescan_blocking(&state.rescan_lock);
    let (ok, n) = persist_final(state, paths);
    // 落盘期间新起的卷操作:它的写入没有进入本次落盘,标记不能清。
    let volume_busy = volume_busy(state);
    if ok && !volume_busy {
        if let Err(e) = session::end(paths) {
            log::warn!("删除会话标记失败({e}):下次启动会多一次全量重扫");
        }
    } else if ok {
        log::warn!("收尾落盘期间卷操作启动:保留会话标记,下次启动重扫");
    } else {
        log::error!("最终落盘失败,保留会话标记:下次启动全量重扫");
    }
    let _ = std::fs::remove_file(paths.socket());
    (ok && !volume_busy, n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::{begin_volume_scan, BaseRef, IndexHolder, OverlaidState, RwLockFailFast};
    use std::path::Path;
    use std::sync::Arc;

    fn paths() -> (tempfile::TempDir, DaemonPaths) {
        let dir = tempfile::tempdir().unwrap();
        let paths = DaemonPaths {
            data_dir: dir.path().to_path_buf(),
        };
        (dir, paths)
    }

    /// Overlaid 态,且合并写必然失败:落盘目标 `index.bin` 被目录占用,写临时
    /// 文件成功但 rename 到目录必 EISDIR。(临时文件名是
    /// `index.bin.<pid>.<seq>.tmp`,不是固定 `index.bin.tmp`,占位 tmp 名挡不住写。)
    fn unflushable_state(paths: &DaemonPaths) -> Arc<EngineState> {
        std::fs::create_dir(paths.index_file()).unwrap();
        let state = Arc::new(EngineState::new());
        let mut idx = engine::index::Index::new();
        idx.insert("/mce-shutdown-probe", engine::entry::NO_PARENT, true);
        *state.holder.write_fail_fast("holder") = IndexHolder::Overlaid(Box::new(OverlaidState {
            base: BaseRef::Heap(idx),
            overlay: engine::overlay::Overlay::new(),
        }));
        state
    }

    /// 突变「成功分支不调 session::end」→ 本测红。
    #[test]
    fn shutdown_persist_clears_marker_and_socket_on_success() {
        let (_dir, paths) = paths();
        session::begin(&paths).unwrap();
        std::fs::write(paths.socket(), b"").unwrap();

        let (ok, n) = shutdown_persist(&EngineState::new(), &paths);

        assert!(ok && n == 0, "Empty 态不写盘,视为成功");
        assert!(
            !paths.running_marker_file().exists(),
            "落盘成功后标记应删除"
        );
        assert!(!paths.socket().exists(), "退出前 socket 应删除");
    }

    /// 突变「失败分支也清标记」→ 本测红。
    #[test]
    fn shutdown_persist_keeps_marker_when_persist_fails() {
        let (_dir, paths) = paths();
        session::begin(&paths).unwrap();
        let state = unflushable_state(&paths);

        let (ok, _) = shutdown_persist(&state, &paths);

        assert!(!ok, "合并写被目录阻挡,应失败");
        assert!(paths.running_marker_file().exists(), "落盘失败必须保留标记");
    }

    /// 恢复未完成(启动装载/启动重扫在途)时收尾:不落盘、保留标记。
    /// 突变「删掉 recovery_pending 检查」→ 本测红。
    #[test]
    fn shutdown_persist_keeps_marker_when_recovery_pending() {
        let (_dir, paths) = paths();
        session::begin(&paths).unwrap();
        let state = EngineState::new();
        state.recovery_pending.store(true, Ordering::SeqCst);

        let (ok, n) = shutdown_persist(&state, &paths);

        assert!(!ok && n == 0, "恢复未完成不得报落盘成功");
        assert!(paths.running_marker_file().exists(), "标记必须保留");
    }

    /// 卷扫描在途时收尾:不落盘、保留标记(半卷落盘 = 永久缺失)。
    /// 突变「删掉落盘前的卷扫描检查」→ 本测红(落盘后测能补抓返回 false,
    /// 但盘面已被写入且 n≠0;这里用可写 Mutable 态钉住「根本不落盘」)。
    #[test]
    fn shutdown_persist_keeps_marker_when_volume_scan_in_progress() {
        let (_dir, paths) = paths();
        session::begin(&paths).unwrap();
        let state = EngineState::new();
        let mut idx = engine::index::Index::new();
        idx.insert("/mce-vol-probe", engine::entry::NO_PARENT, true);
        *state.holder.write_fail_fast("holder") = IndexHolder::Mutable(idx);
        let token = begin_volume_scan(&state, Path::new("/Volumes/MceShutdownProbe"));
        let _ = token;

        let (ok, n) = shutdown_persist(&state, &paths);

        assert!(!ok && n == 0, "卷扫描在途不得报落盘成功");
        assert!(paths.running_marker_file().exists(), "标记必须保留");
        assert!(
            !paths.index_file().exists(),
            "卷扫描在途不得落盘(半卷落盘 = 永久缺失)"
        );
    }

    /// mount 前置段(闸门尚未置位)在途:同样不得落盘/清标记。
    /// 突变「volume_busy 不看 volume_op_depth」→ 本测红。
    #[test]
    fn shutdown_persist_keeps_marker_when_volume_mount_in_progress() {
        let (_dir, paths) = paths();
        session::begin(&paths).unwrap();
        let state = EngineState::new();
        state.volume_op_depth.fetch_add(1, Ordering::SeqCst);

        let (ok, n) = shutdown_persist(&state, &paths);

        assert!(!ok && n == 0, "mount 在途不得报落盘成功");
        assert!(paths.running_marker_file().exists(), "标记必须保留");
    }

    #[test]
    fn terminate_action_matrix() {
        assert!(matches!(
            terminate_action(false, false),
            TerminateAction::None
        ));
        assert!(
            matches!(terminate_action(false, true), TerminateAction::None),
            "stopping 是 Stop 请求的信号,不是终止信号"
        );
        assert!(matches!(
            terminate_action(true, true),
            TerminateAction::WaitForStop
        ));
        assert!(matches!(
            terminate_action(true, false),
            TerminateAction::ShutDown
        ));
    }

    /// 以当前测试二进制再跑单个用例(子进程),数据目录经环境变量传入。
    fn run_terminate_child(
        test_name: &str,
        env_key: &str,
        data: &std::path::Path,
        extra_env: &[(&str, &str)],
    ) -> std::process::Output {
        let exe = std::env::current_exe().expect("测试二进制路径");
        let mut cmd = std::process::Command::new(exe);
        cmd.arg(test_name)
            .arg("--exact")
            .arg("--nocapture")
            .env(env_key, data);
        for (k, v) in extra_env {
            cmd.env(k, v);
        }
        cmd.output().expect("启动测试子进程")
    }

    /// SIGTERM/SIGINT → 监视线程走收尾:落盘成功、标记删除、退出码 0。
    /// 突变「只注册 SIGINT」→ TERM 轮进程被信号终止(code 为 None),断言红;
    /// 突变「只注册 SIGTERM」→ INT 轮同样红。
    #[test]
    fn sigterm_runs_shutdown_and_exits_zero() {
        const ENV: &str = "MCE_TEST_SIGTERM_CHILD";
        if let Some(dir) = std::env::var_os(ENV) {
            let paths = DaemonPaths {
                data_dir: std::path::PathBuf::from(dir),
            };
            session::begin(&paths).unwrap();
            install_terminate_handlers();
            spawn_terminate_watcher(Arc::new(EngineState::new()), paths.clone());
            // sentinel:证明本用例真的被执行(测试名失效时子进程空跑会恒绿)。
            std::fs::write(paths.data_dir.join("child-ran"), b"1").unwrap();
            // 信号号经环境变量选择:父测试对 TERM/INT 各起一个子进程。
            let sig = match std::env::var("MCE_TEST_TERM_SIG").as_deref() {
                Ok("INT") => libc::SIGINT,
                _ => libc::SIGTERM,
            };
            // SAFETY:向自身发送终止信号,验证监视线程。
            unsafe { libc::raise(sig) };
            std::thread::sleep(Duration::from_secs(5));
            std::process::exit(99); // 监视线程未生效才会走到这里
        }
        for sig in ["TERM", "INT"] {
            let data = tempfile::tempdir().unwrap();
            let out = run_terminate_child(
                "daemon::shutdown::tests::sigterm_runs_shutdown_and_exits_zero",
                ENV,
                data.path(),
                &[("MCE_TEST_TERM_SIG", sig)],
            );
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert_eq!(
                out.status.code(),
                Some(0),
                "SIG{sig}:退出码应为 0;stderr: {stderr}"
            );
            assert!(
                data.path().join("child-ran").exists(),
                "SIG{sig}:子进程未执行用例(测试名可能失效)"
            );
            assert!(
                !data.path().join("daemon.running").exists(),
                "SIG{sig}:收尾落盘成功后标记应删除"
            );
        }
    }

    /// 落盘失败的收尾:标记保留,退出码 1。
    #[test]
    fn sigterm_with_failed_persist_keeps_marker_and_exits_nonzero() {
        const ENV: &str = "MCE_TEST_SIGTERM_FAIL_CHILD";
        if let Some(dir) = std::env::var_os(ENV) {
            let paths = DaemonPaths {
                data_dir: std::path::PathBuf::from(dir),
            };
            session::begin(&paths).unwrap();
            let state = unflushable_state(&paths);
            install_terminate_handlers();
            spawn_terminate_watcher(state, paths);
            // SAFETY:向自身发送 SIGTERM,验证监视线程。
            unsafe { libc::raise(libc::SIGTERM) };
            std::thread::sleep(Duration::from_secs(5));
            std::process::exit(99); // 监视线程未生效才会走到这里
        }
        let data = tempfile::tempdir().unwrap();
        let out = run_terminate_child(
            "daemon::shutdown::tests::sigterm_with_failed_persist_keeps_marker_and_exits_nonzero",
            ENV,
            data.path(),
            &[],
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "退出码应为 1;stderr: {stderr}");
        assert!(
            data.path().join("daemon.running").exists(),
            "落盘失败必须保留标记"
        );
    }
}
