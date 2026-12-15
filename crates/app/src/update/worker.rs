//! 下载 → 校验 → 暂存 → 停 daemon → helper → 原子交换 的工作线程编排。
//!
//! 所有事件经 `mpsc` 回投（带 job 代号）；失败时保证：旧版本仍在原位、daemon
//! 已恢复期望运行、不留下未清理的 incoming。

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::Sender;
use std::sync::Arc;

use super::install;
use super::manifest::Release;
use super::state::{ApplyError, UpdateEvent, UpdateEventKind};
use super::{MAX_PACKAGE_BYTES, NO_PROGRESS_TIMEOUT};
use crate::platform;

/// 一次安装任务所需的全部输入（由 UI 线程在开始下载时组装）。
#[allow(dead_code)] // 更新窗口 wiring（后续任务）消费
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
#[allow(dead_code)] // 更新窗口 wiring（后续任务）调用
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
            let _ = std::fs::remove_file(&zip_path);
            return fail(ApplyError::Cancelled);
        }
        Err(platform::DownloadError::Timeout) => {
            let _ = std::fs::remove_file(&zip_path);
            return fail(ApplyError::Timeout);
        }
        Err(platform::DownloadError::Failed(detail)) => {
            log::warn!("更新:下载失败: {detail}");
            let _ = std::fs::remove_file(&zip_path);
            return fail(ApplyError::Network);
        }
    }
    // 2) 大小 + SHA-256
    send(UpdateEventKind::Verifying);
    let actual_size = std::fs::metadata(&zip_path).map(|m| m.len()).unwrap_or(0);
    if actual_size != job.release.size {
        log::warn!("更新:下载大小不符: {actual_size} != {}", job.release.size);
        return fail(ApplyError::SizeMismatch);
    }
    match platform::sha256_file(&zip_path) {
        Ok(hash) if hash == job.release.sha256 => {}
        Ok(hash) => {
            log::warn!("更新:SHA-256 不符: {hash}");
            return fail(ApplyError::HashMismatch);
        }
        Err(err) => {
            log::warn!("更新:SHA-256 计算失败: {err}");
            return fail(ApplyError::HashMismatch);
        }
    }
    // 3) 解包并要求顶层恰好是 macEverything.app
    let extract_dir = staging_dir.join("extract");
    let _ = std::fs::remove_dir_all(&extract_dir);
    if let Err(err) = std::fs::create_dir_all(&extract_dir) {
        log::warn!("更新:创建解包目录失败: {err}");
        return fail(ApplyError::Stage);
    }
    if let Err(err) = platform::extract_zip(&zip_path, &extract_dir) {
        log::warn!("更新:解包失败: {err}");
        return fail(ApplyError::Extract);
    }
    let new_app = extract_dir.join("macEverything.app");
    let top_level: Vec<_> = std::fs::read_dir(&extract_dir)
        .map(|rd| rd.flatten().collect())
        .unwrap_or_default();
    if top_level.len() != 1 || !new_app.is_dir() {
        log::warn!("更新:解包顶层结构不符(期望仅 macEverything.app)");
        return fail(ApplyError::Extract);
    }
    // 4) 签名与版本校验（安全边界）
    match platform::verify_app_bundle(&new_app, &job.release.version) {
        Ok(()) => {}
        Err(platform::VerifyError::Version) => {
            log::warn!("更新:新包版本号与清单不一致");
            return fail(ApplyError::VersionMismatch);
        }
        Err(platform::VerifyError::Signature(detail)) => {
            log::error!("更新:新包签名校验失败(安全事件): {detail}");
            return fail(ApplyError::Signature);
        }
        Err(platform::VerifyError::Other(detail)) => {
            log::warn!("更新:新包信息读取失败: {detail}");
            return fail(ApplyError::Other);
        }
    }
    if cancel.load(std::sync::atomic::Ordering::SeqCst) {
        return fail(ApplyError::Cancelled);
    }
    // 5) 暂存到安装目录（同卷 rename，原子）
    let _ = remove_dir_all_if_exists(&job.incoming);
    if let Err(err) = std::fs::rename(&new_app, &job.incoming) {
        log::warn!("更新:暂存新包失败: {err}");
        return fail(ApplyError::Stage);
    }
    // 6) 停 daemon（落盘索引）
    let _pause = crate::engine_launcher::pause_health_monitor();
    crate::engine_launcher::set_expected_running(false);
    match client::stop(&job.paths) {
        Ok(outcome) => log::info!(
            "更新:已停 daemon(最终 {} 条,persisted={})",
            outcome.final_entry_count,
            outcome.persisted
        ),
        Err(err) if err.to_string().contains("未在运行") => {
            log::info!("更新:daemon 未运行(无需停止)")
        }
        Err(err) => {
            log::warn!("更新:停止引擎失败: {err:#}");
            cleanup_and_restart_engine(&job.incoming, &job.paths);
            return fail(ApplyError::StopDaemon);
        }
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
            cleanup_and_restart_engine(&job.incoming, &job.paths);
            return fail(ApplyError::Helper);
        }
    };
    if let Err(err) = platform::spawn_install_helper(&argv, &job.log_path) {
        log::warn!("更新:helper 派生失败: {err}");
        cleanup_and_restart_engine(&job.incoming, &job.paths);
        return fail(ApplyError::Helper);
    }
    // 8) 原子交换：目标路径始终有完整 App
    if let Err(err) = platform::atomic_swap_paths(&job.incoming, &job.bundle) {
        log::warn!("更新:原子交换失败: {err}");
        cleanup_and_restart_engine(&job.incoming, &job.paths);
        return fail(ApplyError::Swap);
    }
    log::info!("更新:原子交换完成,请求退出以完成安装");
    send(UpdateEventKind::Installing);
    send(UpdateEventKind::ExitRequested);
}

/// 安装中止：清理 incoming 并在后台恢复引擎（与失败路径共用）。
fn cleanup_and_restart_engine(incoming: &std::path::Path, paths: &client::DaemonPaths) {
    let _ = remove_dir_all_if_exists(incoming);
    crate::engine_launcher::set_expected_running(true);
    let paths = paths.clone();
    std::thread::spawn(move || {
        if let Err(err) = crate::engine_launcher::ensure_engine(&paths) {
            log::warn!("更新中止后重启引擎失败: {err:#}");
        }
    });
}

/// 删除目录（不存在不算错）。
fn remove_dir_all_if_exists(path: &std::path::Path) -> std::io::Result<()> {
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
}
