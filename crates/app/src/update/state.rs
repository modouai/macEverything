//! 更新检查 / 下载 / 安装的状态机（纯逻辑；时间经 `_at` 注入单测）。
//!
//! 状态迁移的全部判据都在本文件；网络、文件系统与进程操作由 `worker` 在
//! 工作线程执行，经 `mpsc` 回投 `UpdateEvent`。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::install::InstallBlock;
use super::manifest::{AvailableRelease, CheckOutcome};

/// 检查看门狗：超过此时间无结果按失败处理。
pub const WATCHDOG: Duration = Duration::from_secs(15);

/// 更新阶段（UI 唯一状态源）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdatePhase {
    Idle,
    Checking,
    UpToDate,
    Available { version: String },
    Downloading { received: u64, total: u64 },
    Verifying { version: String },
    Installing { version: String },
    DownloadFailed { version: String, reason: ApplyError },
    Failed,
}

/// 下载/校验/安装失败原因（文案由 `update::apply_error_text` 映射）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)] // 下载/安装流程（后续任务）构造全部错误原因
pub enum ApplyError {
    Cancelled,
    Network,
    Timeout,
    SizeMismatch,
    HashMismatch,
    Extract,
    Signature,
    VersionMismatch,
    Stage,
    StopDaemon,
    Helper,
    Swap,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)] // 下载/安装 worker（后续任务）构造
pub enum UpdateEventKind {
    Progress { received: u64, total: u64 },
    Verifying,
    Installing,
    ExitRequested,
    Failed(ApplyError),
}

/// 工作线程 → 状态机的事件（带 job 代号，旧 job 的迟到事件被忽略）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateEvent {
    pub job: u64,
    pub kind: UpdateEventKind,
}

#[derive(Debug)]
struct Job {
    id: u64,
    rx: Receiver<UpdateEvent>,
    #[allow(dead_code)] // 仅 cancel_download 写入取消位
    cancel: Arc<AtomicBool>,
}

/// 关闭更新窗口的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)] // 更新窗口（后续任务）消费
pub enum CloseResult {
    /// 窗口隐藏。
    Hide,
    /// 下载被取消且窗口隐藏。
    Cancelled,
    /// 校验/安装中不可关闭（调用方发 CancelClose）。
    Refused,
}

/// 检查状态机：同一时刻至多一个在途检查或一个在途安装任务。
#[derive(Debug)]
#[allow(dead_code)] // 更新窗口/安装流程（后续任务）读取
pub struct UpdateState {
    phase: UpdatePhase,
    rx: Option<Receiver<CheckOutcome>>,
    started_at: Option<Instant>,
    release: Option<AvailableRelease>,
    skipped_version: Option<String>,
    window_open: bool,
    eligibility: Option<Result<(), InstallBlock>>,
    job: Option<Job>,
    next_job_id: u64,
    exit_requested: bool,
}

#[allow(dead_code)] // 更新窗口/安装流程（后续任务）调用
impl UpdateState {
    pub fn new(skipped_version: Option<String>) -> Self {
        Self {
            phase: UpdatePhase::Idle,
            rx: None,
            started_at: None,
            release: None,
            skipped_version,
            window_open: false,
            eligibility: None,
            job: None,
            next_job_id: 1,
            exit_requested: false,
        }
    }

    pub fn phase(&self) -> &UpdatePhase {
        &self.phase
    }

    pub fn release(&self) -> Option<&AvailableRelease> {
        self.release.as_ref()
    }

    pub fn window_open(&self) -> bool {
        self.window_open
    }

    pub fn skipped_version(&self) -> Option<&str> {
        self.skipped_version.as_deref()
    }

    pub fn eligibility(&self) -> Option<&Result<(), InstallBlock>> {
        self.eligibility.as_ref()
    }

    /// 提示条要显示的版本号：仅当 `Available` 且未被用户跳过。
    pub fn hint_version(&self) -> Option<&str> {
        match &self.phase {
            UpdatePhase::Available { version }
                if self.skipped_version.as_deref() != Some(version.as_str()) =>
            {
                Some(version)
            }
            _ => None,
        }
    }

    pub fn set_skipped_version(&mut self, version: Option<String>) {
        self.skipped_version = version;
    }

    pub fn set_eligibility(&mut self, result: Result<(), InstallBlock>) {
        self.eligibility = Some(result);
    }

    /// 当前版本已有安装包信息但还没做过资格判定。
    pub fn needs_eligibility(&self) -> bool {
        self.eligibility.is_none()
            && matches!(self.phase, UpdatePhase::Available { .. })
            && self.release.is_some()
    }

    pub fn begin(&mut self) -> Option<Sender<CheckOutcome>> {
        self.begin_at(Instant::now())
    }

    pub fn begin_at(&mut self, now: Instant) -> Option<Sender<CheckOutcome>> {
        if self.rx.is_some() || self.job.is_some() {
            return None;
        }
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.started_at = Some(now);
        self.phase = UpdatePhase::Checking;
        Some(tx)
    }

    pub fn tick(&mut self) -> bool {
        self.tick_at(Instant::now())
    }

    pub fn tick_at(&mut self, now: Instant) -> bool {
        let mut changed = false;
        // —— 检查结果 / 看门狗 ——
        if self.rx.is_some() {
            if self
                .started_at
                .is_some_and(|started| now.saturating_duration_since(started) >= WATCHDOG)
            {
                self.rx = None;
                self.started_at = None;
                self.phase = UpdatePhase::Failed;
                log::warn!("检查更新超时({} 秒无结果)", WATCHDOG.as_secs());
                changed = true;
            } else if let Some(rx) = self.rx.take() {
                match rx.try_recv() {
                    Ok(outcome) => {
                        self.started_at = None;
                        match outcome {
                            CheckOutcome::UpToDate => {
                                self.release = None;
                                self.eligibility = None;
                                self.phase = UpdatePhase::UpToDate;
                            }
                            CheckOutcome::Available { version, release } => {
                                let same = self.release.as_ref().map(|r| r.target.version.as_str())
                                    == Some(version.as_str());
                                if !same || release.is_none() {
                                    self.eligibility = None;
                                }
                                self.release = release;
                                self.phase = UpdatePhase::Available { version };
                            }
                            CheckOutcome::Failed(detail) => {
                                log::warn!("检查更新失败: {detail}");
                                self.phase = UpdatePhase::Failed;
                            }
                        }
                        changed = true;
                    }
                    Err(TryRecvError::Empty) => {
                        self.rx = Some(rx);
                    }
                    Err(TryRecvError::Disconnected) => {
                        self.started_at = None;
                        self.phase = UpdatePhase::Failed;
                        log::warn!("检查更新工作线程异常退出(无结果)");
                        changed = true;
                    }
                }
            }
        }
        // —— 下载 / 安装事件（只认当前 job）——
        if let Some(job) = self.job.take() {
            let mut done = false;
            loop {
                match job.rx.try_recv() {
                    Ok(ev) if ev.job == job.id => match ev.kind {
                        UpdateEventKind::Progress { received, total } => {
                            if let UpdatePhase::Downloading { .. } = self.phase {
                                let total = total.max(1);
                                let received = received.min(total);
                                let next = UpdatePhase::Downloading { received, total };
                                if next != self.phase {
                                    self.phase = next;
                                    changed = true;
                                }
                            }
                        }
                        UpdateEventKind::Verifying => {
                            if let Some(version) = self.current_version() {
                                let next = UpdatePhase::Verifying { version };
                                if next != self.phase {
                                    self.phase = next;
                                    changed = true;
                                }
                            }
                        }
                        UpdateEventKind::Installing => {
                            if let Some(version) = self.current_version() {
                                let next = UpdatePhase::Installing { version };
                                if next != self.phase {
                                    self.phase = next;
                                    changed = true;
                                }
                            }
                        }
                        UpdateEventKind::ExitRequested => {
                            if !self.exit_requested {
                                self.exit_requested = true;
                                changed = true;
                            }
                            done = true;
                        }
                        UpdateEventKind::Failed(err) => {
                            let busy = matches!(
                                self.phase,
                                UpdatePhase::Downloading { .. }
                                    | UpdatePhase::Verifying { .. }
                                    | UpdatePhase::Installing { .. }
                            );
                            if busy {
                                let version = self.current_version().unwrap_or_default();
                                let next = if err == ApplyError::Cancelled {
                                    UpdatePhase::Available { version }
                                } else {
                                    UpdatePhase::DownloadFailed {
                                        version,
                                        reason: err,
                                    }
                                };
                                if next != self.phase {
                                    self.phase = next;
                                    changed = true;
                                }
                            }
                            done = true;
                        }
                    },
                    Ok(_) => {} // 旧 job 的迟到事件
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        done = true;
                    }
                }
            }
            if !done {
                self.job = Some(job);
            }
        }
        changed
    }

    fn current_version(&self) -> Option<String> {
        match &self.phase {
            UpdatePhase::Available { version }
            | UpdatePhase::Verifying { version }
            | UpdatePhase::Installing { version }
            | UpdatePhase::DownloadFailed { version, .. } => Some(version.clone()),
            _ => self.release.as_ref().map(|r| r.target.version.clone()),
        }
    }

    pub fn spawn_failed(&mut self, detail: String) {
        self.rx = None;
        self.started_at = None;
        self.phase = UpdatePhase::Failed;
        log::warn!("检查更新工作线程启动失败: {detail}");
    }

    // —— 更新窗口 ——

    pub fn open_window(&mut self) {
        self.window_open = true;
    }

    /// 隐藏窗口（「稍后提醒」/外部动作）。
    pub fn hide_window(&mut self) {
        self.window_open = false;
    }

    /// 关闭窗口：下载中 = 取消并隐藏；校验/安装中 = 拒绝；其余 = 隐藏。
    pub fn close_window(&mut self) -> CloseResult {
        match self.phase {
            UpdatePhase::Verifying { .. } | UpdatePhase::Installing { .. } => CloseResult::Refused,
            UpdatePhase::Downloading { .. } => {
                self.cancel_download();
                self.window_open = false;
                CloseResult::Cancelled
            }
            _ => {
                self.window_open = false;
                CloseResult::Hide
            }
        }
    }

    // —— 下载 / 安装 ——

    /// 开始下载并安装；只在 `Available`（带安装包）或 `DownloadFailed` 时可开始。
    pub fn begin_download(&mut self) -> Option<(u64, Sender<UpdateEvent>, Arc<AtomicBool>)> {
        let version = match &self.phase {
            UpdatePhase::Available { version } => version.clone(),
            UpdatePhase::DownloadFailed { version, .. } => version.clone(),
            _ => return None,
        };
        let target = self.release.as_ref()?.target.clone();
        if target.version != version {
            return None;
        }
        let id = self.next_job_id;
        self.next_job_id += 1;
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        self.job = Some(Job {
            id,
            rx,
            cancel: Arc::clone(&cancel),
        });
        self.phase = UpdatePhase::Downloading {
            received: 0,
            total: target.size.max(1),
        };
        Some((id, tx, cancel))
    }

    /// 取消下载：置取消位并回到 `Available`；worker 的迟到 `Failed(Cancelled)` 被忽略。
    pub fn cancel_download(&mut self) {
        if let Some(job) = &self.job {
            job.cancel.store(true, Ordering::SeqCst);
        }
        if let (UpdatePhase::Downloading { .. }, Some(release)) = (&self.phase, &self.release) {
            self.phase = UpdatePhase::Available {
                version: release.target.version.clone(),
            };
        }
    }

    /// 取走「退出以完成安装」请求（一次性）。
    pub fn take_exit_requested(&mut self) -> bool {
        std::mem::take(&mut self.exit_requested)
    }
}

impl Default for UpdateState {
    fn default() -> Self {
        Self::new(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::update::manifest::{Notes, Release};
    use std::time::Duration;

    fn release(version: &str) -> AvailableRelease {
        let r = Release {
            version: version.into(),
            date: "2026-12-20".into(),
            size: 1000,
            sha256: "a".repeat(64),
            url: format!("https://maceverything.modouai.dev/downloads/macEverything-{version}.zip"),
            min_macos: None,
            notes: Notes::default(),
        };
        AvailableRelease {
            target: r.clone(),
            newer: vec![r],
        }
    }

    #[test]
    fn state_machine_accepts_one_result_and_rejects_concurrent_checks() {
        let t0 = Instant::now();
        let mut state = UpdateState::new(None);
        assert_eq!(state.phase(), &UpdatePhase::Idle);

        let tx = state.begin_at(t0).expect("首次检查应开始");
        assert!(state.begin_at(t0).is_none(), "检查中不得并发");
        assert_eq!(state.phase(), &UpdatePhase::Checking);

        tx.send(CheckOutcome::Available {
            version: "2.4.0".into(),
            release: Some(release("2.4.0")),
        })
        .unwrap();
        assert!(state.tick_at(t0 + Duration::from_millis(1)));
        assert_eq!(
            state.phase(),
            &UpdatePhase::Available {
                version: "2.4.0".into()
            }
        );
        assert!(state.release().is_some());
        assert!(
            !state.tick_at(t0 + Duration::from_secs(1)),
            "无在途请求不变化"
        );
    }

    #[test]
    fn watchdog_fails_after_timeout_and_discards_queued_result() {
        let t0 = Instant::now();
        let mut state = UpdateState::new(None);
        let tx = state.begin_at(t0).unwrap();

        assert!(!state.tick_at(t0 + Duration::from_secs(14)));
        tx.send(CheckOutcome::Available {
            version: "9.9.9".into(),
            release: None,
        })
        .unwrap();
        assert!(state.tick_at(t0 + WATCHDOG));
        assert_eq!(state.phase(), &UpdatePhase::Failed);

        let _ = tx.send(CheckOutcome::Available {
            version: "9.9.9".into(),
            release: None,
        });
        assert!(
            !state.tick_at(t0 + Duration::from_secs(16)),
            "超时后忽略迟到结果"
        );
        assert_eq!(state.phase(), &UpdatePhase::Failed);
    }

    #[test]
    fn spawn_failure_and_timeout_allow_retry() {
        let t0 = Instant::now();
        let mut state = UpdateState::new(None);

        let _tx = state.begin_at(t0).unwrap();
        state.spawn_failed("boom".into());
        assert_eq!(state.phase(), &UpdatePhase::Failed);

        let tx = state
            .begin_at(t0 + Duration::from_secs(1))
            .expect("启动失败后应可重试");
        tx.send(CheckOutcome::UpToDate).unwrap();
        assert!(state.tick_at(t0 + Duration::from_secs(2)));
        assert_eq!(state.phase(), &UpdatePhase::UpToDate);

        let _tx = state.begin_at(t0 + Duration::from_secs(3)).unwrap();
        assert!(state.tick_at(t0 + Duration::from_secs(3) + WATCHDOG));
        assert_eq!(state.phase(), &UpdatePhase::Failed);
        assert!(
            state.begin_at(t0 + Duration::from_secs(20)).is_some(),
            "看门狗超时后应可重试"
        );
    }

    #[test]
    fn disconnected_worker_fails_without_hanging() {
        let mut state = UpdateState::new(None);
        let tx = state.begin_at(Instant::now()).unwrap();
        drop(tx);
        assert!(state.tick_at(Instant::now()));
        assert_eq!(state.phase(), &UpdatePhase::Failed);
    }

    #[test]
    fn hint_bar_respects_skipped_version() {
        let mut state = UpdateState::new(None);
        state.release = Some(release("2.9.0"));
        state.phase = UpdatePhase::Available {
            version: "2.9.0".into(),
        };
        assert_eq!(state.hint_version(), Some("2.9.0"));
        state.set_skipped_version(Some("2.9.0".into()));
        assert_eq!(state.hint_version(), None);
        state.set_skipped_version(Some("2.8.9".into()));
        assert_eq!(state.hint_version(), Some("2.9.0"), "跳过的是旧版本仍提示");
    }

    #[test]
    fn download_progress_and_success_flow() {
        let mut state = UpdateState::new(None);
        state.release = Some(release("2.9.0"));
        state.phase = UpdatePhase::Available {
            version: "2.9.0".into(),
        };

        let (id, tx, _cancel) = state.begin_download().expect("Available 应可开始");
        assert_eq!(
            state.phase(),
            &UpdatePhase::Downloading {
                received: 0,
                total: 1000
            }
        );

        tx.send(UpdateEvent {
            job: id,
            kind: UpdateEventKind::Progress {
                received: 400,
                total: 1000,
            },
        })
        .unwrap();
        assert!(state.tick());
        assert_eq!(
            state.phase(),
            &UpdatePhase::Downloading {
                received: 400,
                total: 1000
            }
        );

        tx.send(UpdateEvent {
            job: id,
            kind: UpdateEventKind::Verifying,
        })
        .unwrap();
        assert!(state.tick());
        assert_eq!(
            state.phase(),
            &UpdatePhase::Verifying {
                version: "2.9.0".into()
            }
        );

        tx.send(UpdateEvent {
            job: id,
            kind: UpdateEventKind::Installing,
        })
        .unwrap();
        tx.send(UpdateEvent {
            job: id,
            kind: UpdateEventKind::ExitRequested,
        })
        .unwrap();
        assert!(state.tick());
        assert_eq!(
            state.phase(),
            &UpdatePhase::Installing {
                version: "2.9.0".into()
            }
        );
        assert!(state.take_exit_requested());
        assert!(!state.take_exit_requested(), "一次性");
    }

    #[test]
    fn cancel_download_ignores_late_events_and_allows_retry() {
        let mut state = UpdateState::new(None);
        state.release = Some(release("2.9.0"));
        state.phase = UpdatePhase::Available {
            version: "2.9.0".into(),
        };
        let (id, tx, cancel) = state.begin_download().unwrap();

        state.cancel_download();
        assert!(cancel.load(Ordering::SeqCst));
        assert_eq!(
            state.phase(),
            &UpdatePhase::Available {
                version: "2.9.0".into()
            }
        );

        tx.send(UpdateEvent {
            job: id,
            kind: UpdateEventKind::Failed(ApplyError::Cancelled),
        })
        .unwrap();
        assert!(!state.tick(), "迟到取消事件不产生状态变化");
        assert_eq!(
            state.phase(),
            &UpdatePhase::Available {
                version: "2.9.0".into()
            }
        );

        let (_id2, _tx2, _c2) = state.begin_download().expect("取消后可重试");
        assert!(matches!(state.phase(), UpdatePhase::Downloading { .. }));
    }

    #[test]
    fn failure_phase_and_close_window_semantics() {
        let mut state = UpdateState::new(None);
        state.release = Some(release("2.9.0"));
        state.phase = UpdatePhase::Available {
            version: "2.9.0".into(),
        };
        state.open_window();

        let (_id, _tx, _) = state.begin_download().unwrap();
        assert_eq!(state.close_window(), CloseResult::Cancelled);
        assert!(!state.window_open());
        assert_eq!(
            state.phase(),
            &UpdatePhase::Available {
                version: "2.9.0".into()
            }
        );

        let (id2, tx2, _) = state.begin_download().unwrap();
        tx2.send(UpdateEvent {
            job: id2,
            kind: UpdateEventKind::Failed(ApplyError::Network),
        })
        .unwrap();
        assert!(state.tick());
        assert_eq!(
            state.phase(),
            &UpdatePhase::DownloadFailed {
                version: "2.9.0".into(),
                reason: ApplyError::Network
            }
        );

        state.open_window();
        let (id3, tx3, _) = state.begin_download().expect("DownloadFailed 可重试");
        assert!(id3 > id2);
        tx3.send(UpdateEvent {
            job: id3,
            kind: UpdateEventKind::Verifying,
        })
        .unwrap();
        assert!(state.tick());
        assert_eq!(state.close_window(), CloseResult::Refused, "校验中不可关");
        assert!(state.window_open());
        tx3.send(UpdateEvent {
            job: id3,
            kind: UpdateEventKind::Installing,
        })
        .unwrap();
        assert!(state.tick());
        assert_eq!(state.close_window(), CloseResult::Refused, "安装中不可关");
    }
}
