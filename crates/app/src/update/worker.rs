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
pub fn run(job: InstallJob, id: u64, tx: Sender<UpdateEvent>, cancel: Arc<AtomicBool>) {
    let send = |kind: UpdateEventKind| {
        let _ = tx.send(UpdateEvent { job: id, kind });
    };
    let fail = |err: ApplyError| {
        let _ = tx.send(UpdateEvent {
            job: id,
            kind: UpdateEventKind::Failed(err),
        });
    };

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
        MAX_PACKAGE_BYTES,
        &cancel,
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
        Err(platform::DownloadError::Failed(detail)) => {
            log::warn!("更新:下载失败: {detail}");
            cleanup_staging(&staging_dir);
            return fail(ApplyError::Network);
        }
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
        crate::engine_launcher::set_expected_running(was_expected);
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
        crate::engine_launcher::set_expected_running(was_expected);
        return fail(ApplyError::Cancelled);
    }
    // 6) 停 daemon（落盘索引）
    let pause = crate::engine_launcher::pause_health_monitor();
    crate::engine_launcher::set_expected_running(false);
    match client::stop_if_running(&job.paths) {
        Ok(Some(outcome)) => {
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
            fail(ApplyError::StopDaemon);
            cleanup_staging(&staging_dir);
            cleanup_and_restart_engine(&job.incoming, &job.paths, was_expected, Some(pause));
            return;
        }
    }
    // 取消检查 3/3：helper 尚未派生，取消仍可安全回退（清理 incoming 并恢复引擎）。
    if cancel.load(Ordering::SeqCst) {
        fail(ApplyError::Cancelled);
        cleanup_staging(&staging_dir);
        cleanup_and_restart_engine(&job.incoming, &job.paths, was_expected, Some(pause));
        return;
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
            fail(ApplyError::Helper);
            cleanup_staging(&staging_dir);
            cleanup_and_restart_engine(&job.incoming, &job.paths, was_expected, Some(pause));
            return;
        }
    };
    if let Err(err) = platform::spawn_install_helper(&argv, &job.log_path) {
        log::warn!("更新:helper 派生失败: {err}");
        fail(ApplyError::Helper);
        cleanup_staging(&staging_dir);
        cleanup_and_restart_engine(&job.incoming, &job.paths, was_expected, Some(pause));
        return;
    }
    // 8) 原子交换：目标路径始终有完整 App
    // 取消的不可回退点：helper 已派生并等待本进程退出，此后的取消意向故意忽略
    // （否则 helper 会在退出后按旧参数交换已被清理的 incoming）。
    if let Err(err) = platform::atomic_swap_paths(&job.incoming, &job.bundle) {
        log::warn!("更新:原子交换失败: {err}");
        fail(ApplyError::Swap);
        cleanup_staging(&staging_dir);
        cleanup_and_restart_engine(&job.incoming, &job.paths, was_expected, Some(pause));
        return;
    }
    cleanup_staging(&staging_dir);
    log::info!("更新:原子交换完成,请求退出以完成安装");
    send(UpdateEventKind::ExitRequested);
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

/// 安装中止：清理 incoming 并在后台恢复引擎（与失败路径共用）。
///
/// `prev_expected` 为启动本任务前的期望运行态；`false` 时只恢复期望态、不拉起。
/// `pause` 交给重启线程持有，使监控暂停覆盖整个 `ensure_engine` 调用。
fn cleanup_and_restart_engine(
    incoming: &Path,
    paths: &client::DaemonPaths,
    prev_expected: bool,
    pause: Option<crate::engine_launcher::HealthMonitorPause>,
) {
    if let Err(err) = remove_dir_all_if_exists(incoming) {
        log::warn!("更新中止:清理 incoming 失败: {err}");
    }
    crate::engine_launcher::set_expected_running(prev_expected);
    if !prev_expected {
        return;
    }
    let paths = paths.clone();
    if let Err(err) = std::thread::Builder::new()
        .name("update-restart".into())
        .spawn(move || {
            let _pause = pause;
            if let Err(err) = crate::engine_launcher::ensure_engine(&paths) {
                log::warn!("更新中止后重启引擎失败: {err:#}");
            }
        })
    {
        log::warn!("更新中止后重启引擎线程启动失败: {err}");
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
