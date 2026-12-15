//! 下载 → 校验 → 暂存 → 停 daemon → helper → 原子交换 的工作线程编排。
//!
//! 所有事件经 `mpsc` 回投（带 job 代号）；失败时保证：旧版本仍在原位、daemon
//! 已恢复期望运行、不留下未清理的 incoming 与暂存目录。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;

use super::install;
use super::manifest::Release;
use super::state::{ApplyError, UpdateEvent, UpdateEventKind};
use super::{MAX_PACKAGE_BYTES, NO_PROGRESS_TIMEOUT};
use crate::platform;

/// 一次安装任务所需的全部输入（由 UI 线程在开始下载时组装）。
#[derive(Debug, Clone)]
pub struct InstallJob {
    pub release: Release,
    /// 当前 App 的 `.app` 包路径（目标）。
    pub bundle: PathBuf,
    /// 安装目录内的暂存新包路径（`.macEverything-incoming-<pid>.app`）。
    pub incoming: PathBuf,
    /// 更新缓存根目录（`~/Library/Caches/macEverything/updates`）。
    pub updates_dir: PathBuf,
    /// helper 日志路径（`<updates_dir>/install.log`）。
    pub log_path: PathBuf,
    /// 清单地址的主机（下载 URL 必须同主机）。
    pub expected_host: String,
    pub paths: client::DaemonPaths,
}

/// 执行一次安装任务（在专用工作线程运行；不触碰 UI 与共享态）。
///
/// `notify`：每发出非进度事件（Verifying/Installing/Failed/ExitRequested）后调用，
/// 由调用方 `request_repaint` 唤醒 UI，避免事件在下一帧才被 tick 消费。
pub fn run(
    job: InstallJob,
    id: u64,
    tx: Sender<UpdateEvent>,
    cancel: Arc<AtomicBool>,
    notify: impl Fn(),
) {
    let send = |kind: UpdateEventKind| {
        if tx.send(UpdateEvent { job: id, kind }).is_ok() {
            notify();
        }
    };
    let fail = |err: ApplyError| send(UpdateEventKind::Failed(err));

    // 1) 下载到缓存目录（直接落文件，不进内存）
    let (staging_dir, zip_path) = install::staging_paths(&job.updates_dir, &job.release.version);
    if let Err(err) = std::fs::create_dir_all(&staging_dir) {
        log::warn!("更新:创建暂存目录失败: {err}");
        return fail(ApplyError::Stage);
    }
    let _ = std::fs::remove_file(&zip_path);
    let progress = |received: u64, total: u64| {
        let total = if total > 0 { total } else { job.release.size };
        let _ = tx.send(UpdateEvent {
            job: id,
            kind: UpdateEventKind::Progress {
                received: received.min(total),
                total,
            },
        });
    };
    match platform::download_file(
        &job.release.url,
        &zip_path,
        &job.expected_host,
        job.release.size.min(MAX_PACKAGE_BYTES),
        Arc::clone(&cancel),
        &progress,
        NO_PROGRESS_TIMEOUT,
    ) {
        Ok(()) => {}
        Err(platform::DownloadError::Cancelled) => {
            cleanup_staging(&staging_dir);
            return fail(ApplyError::Cancelled);
        }
        Err(platform::DownloadError::Timeout) => {
            cleanup_staging(&staging_dir);
            return fail(ApplyError::Timeout);
        }
        Err(platform::DownloadError::TooLarge) => {
            log::warn!("更新:下载超过清单大小 {} 字节", job.release.size);
            cleanup_staging(&staging_dir);
            return fail(ApplyError::SizeMismatch);
        }
        Err(platform::DownloadError::Failed(detail)) => {
            log::warn!("更新:下载失败: {detail}");
            cleanup_staging(&staging_dir);
            return fail(ApplyError::Network);
        }
    }
    // 取消检查 0/3：下载完成但尚未进入大小/SHA/解包/验签前先响应取消，
    // 避免取消后仍做数秒校验/解包并拖住下一次重试。
    if cancel.load(Ordering::SeqCst) {
        cleanup_staging(&staging_dir);
        return fail(ApplyError::Cancelled);
    }
    // 2) 大小 + SHA-256
    send(UpdateEventKind::Verifying);
    let actual_size = match std::fs::metadata(&zip_path) {
        Ok(meta) => meta.len(),
        Err(err) => {
            log::warn!("更新:读取下载文件元数据失败: {err}");
            0
        }
    };
    if actual_size != job.release.size {
        log::warn!("更新:下载大小不符: {actual_size} != {}", job.release.size);
        cleanup_staging(&staging_dir);
        return fail(ApplyError::SizeMismatch);
    }
    match platform::sha256_file(&zip_path) {
        Ok(hash) if hash == job.release.sha256 => {}
        Ok(hash) => {
            log::warn!("更新:SHA-256 不符: {hash}");
            cleanup_staging(&staging_dir);
            return fail(ApplyError::HashMismatch);
        }
        Err(err) => {
            log::warn!("更新:SHA-256 计算失败: {err}");
            cleanup_staging(&staging_dir);
            return fail(ApplyError::HashMismatch);
        }
    }
    // 3) 解包并要求顶层恰好是 macEverything.app
    // 信任模型：归档已通过大小 + SHA-256 校验，内容视为可信；签名校验是纵深防御。
    // 解包目录按 job id 唯一命名：NSBundle 按路径缓存 bundle 信息，重试复用同一
    // 路径会读到旧的 Info.plist。
    let extract_dir = staging_dir.join(format!("extract-{id}"));
    let _ = std::fs::remove_dir_all(&extract_dir);
    if let Err(err) = std::fs::create_dir_all(&extract_dir) {
        log::warn!("更新:创建解包目录失败: {err}");
        cleanup_staging(&staging_dir);
        return fail(ApplyError::Stage);
    }
    if let Err(err) = platform::extract_zip(&zip_path, &extract_dir) {
        log::warn!("更新:解包失败: {err}");
        cleanup_staging(&staging_dir);
        return fail(ApplyError::Extract);
    }
    let new_app = extract_dir.join("macEverything.app");
    let top_level: Vec<(String, bool)> = match std::fs::read_dir(&extract_dir) {
        Ok(rd) => rd
            .filter_map(|entry| match entry {
                Ok(entry) => {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    // `DirEntry::file_type` 不跟随符号链接：符号链接不算目录。
                    let is_dir = match entry.file_type() {
                        Ok(ft) => ft.is_dir(),
                        Err(err) => {
                            log::warn!("更新:读取解包目录项类型失败: {err}");
                            false
                        }
                    };
                    Some((name, is_dir))
                }
                Err(err) => {
                    log::warn!("更新:读取解包目录项失败: {err}");
                    None
                }
            })
            .collect(),
        Err(err) => {
            log::warn!("更新:读取解包目录失败: {err}");
            Vec::new()
        }
    };
    if !top_level_ok(&top_level) {
        log::warn!("更新:解包顶层结构不符(期望仅 macEverything.app)");
        cleanup_staging(&staging_dir);
        return fail(ApplyError::Extract);
    }
    // 4) 签名与版本校验（安全边界）
    match platform::verify_app_bundle(&new_app, &job.release.version) {
        Ok(()) => {}
        Err(platform::VerifyError::Version) => {
            log::warn!("更新:新包版本号与清单不一致");
            cleanup_staging(&staging_dir);
            return fail(ApplyError::VersionMismatch);
        }
        Err(platform::VerifyError::Signature(detail)) => {
            log::error!("更新:新包签名校验失败(安全事件): {detail}");
            cleanup_staging(&staging_dir);
            return fail(ApplyError::Signature);
        }
        Err(platform::VerifyError::Other(detail)) => {
            log::warn!("更新:新包信息读取失败: {detail}");
            cleanup_staging(&staging_dir);
            return fail(ApplyError::Other);
        }
    }
    let was_expected = crate::engine_launcher::expected_running();
    // 取消检查 1/3：尚未改动安装目录与引擎状态，清理暂存后退出。
    if cancel.load(Ordering::SeqCst) {
        let _ = remove_dir_all_if_exists(&job.incoming);
        cleanup_staging(&staging_dir);
        return fail(ApplyError::Cancelled);
    }
    // 校验通过后、破坏性步骤（重命名/停 daemon/交换）前即进入 Installing（设计 §7）。
    send(UpdateEventKind::Installing);
    // 5) 暂存到安装目录（同卷 rename，原子）
    let _ = remove_dir_all_if_exists(&job.incoming);
    if let Err(err) = std::fs::rename(&new_app, &job.incoming) {
        log::warn!("更新:暂存新包失败: {err}");
        cleanup_staging(&staging_dir);
        return fail(ApplyError::Stage);
    }
    // 取消检查 2/3：停 daemon 前（尚未暂停监控、未改期望态）。
    if cancel.load(Ordering::SeqCst) {
        let _ = remove_dir_all_if_exists(&job.incoming);
        cleanup_staging(&staging_dir);
        return fail(ApplyError::Cancelled);
    }
    // 6) 停 daemon（落盘索引）——此后进入「引擎已停」临界区，用 RAII 守卫保证
    // 任何失败/取消（乃至 panic 展开）都会清理 incoming、杀掉未派生的 helper 并
    // 恢复引擎；只有原子交换成功才 disarm。
    let pause = crate::engine_launcher::pause_health_monitor();
    crate::engine_launcher::set_expected_running(false);
    let mut restore =
        EngineRestoreGuard::new(job.incoming.clone(), job.paths.clone(), was_expected, pause);
    match client::stop_if_running(&job.paths) {
        Ok(Some(outcome)) => {
            restore.mark_daemon_stopped(true);
            log::info!(
                "更新:已停 daemon(最终 {} 条,persisted={})",
                outcome.final_entry_count,
                outcome.persisted
            );
            if !outcome.persisted {
                log::warn!("更新:停止 daemon 时最终快照未落盘,下次启动将全量重扫");
            }
        }
        Ok(None) => log::info!("更新:daemon 未运行(无需停止)"),
        Err(err) => {
            log::warn!("更新:停止引擎失败: {err:#}");
            cleanup_staging(&staging_dir);
            restore.restore();
            return fail(ApplyError::StopDaemon);
        }
    }
    // 取消检查 3/3：helper 尚未派生，取消仍可安全回退（清理 incoming 并恢复引擎）。
    if cancel.load(Ordering::SeqCst) {
        cleanup_staging(&staging_dir);
        restore.restore();
        return fail(ApplyError::Cancelled);
    }
    // 7) 派生 helper（在交换前：交换成功时 helper 已在等本进程退出）
    let argv = match install::helper_argv(
        std::process::id(),
        &job.incoming,
        &job.bundle,
        &job.log_path,
    ) {
        Ok(argv) => argv,
        Err(err) => {
            log::warn!("更新:helper 参数非法: {err}");
            cleanup_staging(&staging_dir);
            restore.restore();
            return fail(ApplyError::Helper);
        }
    };
    let helper = match platform::spawn_install_helper(&argv, &job.log_path) {
        Ok(helper) => helper,
        Err(err) => {
            log::warn!("更新:helper 派生失败: {err}");
            cleanup_staging(&staging_dir);
            restore.restore();
            return fail(ApplyError::Helper);
        }
    };
    restore.set_helper(helper);
    // 8) 原子交换：目标路径始终有完整 App
    // 取消的不可回退点：helper 已派生并等待本进程退出，此后的取消意向故意忽略
    // （否则 helper 会在退出后按旧参数交换已被清理的 incoming）。
    if let Err(err) = platform::atomic_swap_paths(&job.incoming, &job.bundle) {
        log::warn!("更新:原子交换失败: {err}");
        cleanup_staging(&staging_dir);
        // 必须先杀 helper 并恢复引擎，再发终态事件（否则残留 helper 会在 App
        // 退出后拉起旧包；UI 也可能在清理/恢复完成前启动重试）。
        restore.restore();
        return fail(ApplyError::Swap);
    }
    // 交换成功：incoming 已是旧包（交给 helper 在 App 退出后删除），helper 继续
    // 等待本进程退出再拉起新包；不恢复引擎、不清 incoming。
    restore.disarm();
    cleanup_staging(&staging_dir);
    log::info!("更新:原子交换完成,请求退出以完成安装");
    send(UpdateEventKind::ExitRequested);
}

/// 引擎停摆恢复守卫：失败/取消/panic 时清理 incoming、终止已派生 helper，并
/// 按「此前期望运行 **或** 实际停掉了运行中的 daemon」恢复引擎。
struct EngineRestoreGuard {
    incoming: PathBuf,
    paths: client::DaemonPaths,
    prev_expected: bool,
    daemon_stopped: bool,
    pause: Option<crate::engine_launcher::HealthMonitorPause>,
    helper: Option<platform::InstallHelper>,
    armed: bool,
}

impl EngineRestoreGuard {
    fn new(
        incoming: PathBuf,
        paths: client::DaemonPaths,
        prev_expected: bool,
        pause: crate::engine_launcher::HealthMonitorPause,
    ) -> Self {
        Self {
            incoming,
            paths,
            prev_expected,
            daemon_stopped: false,
            pause: Some(pause),
            helper: None,
            armed: true,
        }
    }

    fn mark_daemon_stopped(&mut self, stopped: bool) {
        self.daemon_stopped = stopped;
    }

    fn set_helper(&mut self, helper: platform::InstallHelper) {
        self.helper = Some(helper);
    }

    /// 交换成功：放弃恢复职责（保留 pause 至 Drop 自动解除暂停）。
    fn disarm(mut self) {
        self.armed = false;
        if let Some(helper) = self.helper.take() {
            helper.disarm();
        }
    }

    /// 失败/取消/panic：终止 helper（如有）→ 清理 incoming → 恢复引擎。
    /// 同步完成确保 `ensure_engine` 期间 pause 持续生效，并在发送终态事件前结束。
    fn restore(&mut self) {
        if !self.armed {
            return;
        }
        self.armed = false;
        if let Some(helper) = self.helper.take() {
            helper.terminate();
        }
        if let Err(err) = remove_dir_all_if_exists(&self.incoming) {
            log::warn!("更新中止:清理 incoming 失败: {err}");
        }
        let restart = should_restart_engine(self.prev_expected, self.daemon_stopped);
        crate::engine_launcher::set_expected_running(restart);
        if !restart {
            return;
        }
        // 持有 pause 直到 ensure_engine 返回，避免健康监控介入本次恢复。
        let _pause = self.pause.take();
        if let Err(err) = crate::engine_launcher::ensure_engine(&self.paths) {
            log::warn!("更新中止后重启引擎失败: {err:#}");
        }
    }
}

impl Drop for EngineRestoreGuard {
    fn drop(&mut self) {
        self.restore();
    }
}

/// 失败恢复时是否应把引擎拉回运行：此前期望运行，或更新流程实际停掉了
/// 一个正在运行的 daemon（即使 App 的期望位是 false，如就绪超时/CLI 手动启动）。
fn should_restart_engine(prev_expected: bool, daemon_stopped: bool) -> bool {
    prev_expected || daemon_stopped
}

/// 解包顶层结构与期望完全一致：仅一个名为 `macEverything.app` 的目录。
fn top_level_ok(entries: &[(String, bool)]) -> bool {
    matches!(entries, [(name, is_dir)] if name == "macEverything.app" && *is_dir)
}

/// 清理版本暂存目录（zip + extract），失败只记日志。
fn cleanup_staging(staging_dir: &Path) {
    if let Err(err) = remove_dir_all_if_exists(staging_dir) {
        log::warn!("更新:清理暂存目录失败: {err}");
    }
}

/// 删除目录（不存在不算错）。
fn remove_dir_all_if_exists(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remove_dir_all_if_exists_nonexistent_is_ok() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("does-not-exist");
        assert!(remove_dir_all_if_exists(&missing).is_ok());
    }

    #[test]
    fn remove_dir_all_if_exists_removes_tree() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("incoming.app");
        std::fs::create_dir_all(target.join("Contents/MacOS")).unwrap();
        std::fs::write(target.join("Contents/MacOS/macEverything"), b"x").unwrap();
        assert!(remove_dir_all_if_exists(&target).is_ok());
        assert!(!target.exists());
    }

    #[test]
    fn should_restart_engine_when_expected_or_daemon_actually_stopped() {
        assert!(!should_restart_engine(false, false));
        assert!(should_restart_engine(true, false));
        assert!(should_restart_engine(false, true), "实际停过引擎必须恢复");
        assert!(should_restart_engine(true, true));
    }

    #[test]
    fn top_level_ok_requires_exact_app_directory() {
        let app = ("macEverything.app".to_string(), true);
        assert!(top_level_ok(std::slice::from_ref(&app)));
        // 空目录。
        assert!(!top_level_ok(&[]));
        // 多出顶层条目。
        assert!(!top_level_ok(&[
            app.clone(),
            ("__MACOSX".to_string(), true)
        ]));
        // 名字不符。
        assert!(!top_level_ok(&[("SomethingElse.app".to_string(), true)]));
        // 同名但不是目录（含符号链接：file_type 不跟随链接，is_dir=false）。
        assert!(!top_level_ok(&[("macEverything.app".to_string(), false)]));
    }
}
