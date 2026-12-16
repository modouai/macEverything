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
pub enum ApplyError {
    Cancelled,
    Interrupted,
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
    cancel: Arc<AtomicBool>,
}

/// 关闭更新窗口的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseResult {
    /// 窗口隐藏。
    Hide,
    /// 下载被取消且窗口隐藏。
    Cancelled,
    /// 校验/安装中不可关闭（viewport 关闭路径发 CancelClose，经下一帧
    /// viewport pass 的 CancelClose 机制消费）。
    Refused,
}

/// 检查状态机：同一时刻至多一个在途检查或一个在途安装任务。
#[derive(Debug)]
pub struct UpdateState {
    phase: UpdatePhase,
    rx: Option<Receiver<CheckOutcome>>,
    started_at: Option<Instant>,
    release: Option<AvailableRelease>,
    skipped_version: Option<String>,
    window_open: bool,
    /// 更新窗口是否已做过首次居中（之后重开只置前，保留用户拖动位置）。
    positioned_once: bool,
    eligibility: Option<Result<(), InstallBlock>>,
    job: Option<Job>,
    next_job_id: u64,
    exit_requested: bool,
}

impl UpdateState {
    pub fn new(skipped_version: Option<String>) -> Self {
        Self {
            phase: UpdatePhase::Idle,
            rx: None,
            started_at: None,
            release: None,
            skipped_version,
            window_open: false,
            positioned_once: false,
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
        // 安装中拒绝重查：避免定时/手动检查覆盖 `Installing`，抢在进程退出之前。
        if self.rx.is_some()
            || self.job.is_some()
            || matches!(self.phase, UpdatePhase::Installing { .. })
        {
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
                self.release = None;
                self.eligibility = None;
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
                                let same = match (&self.release, &release) {
                                    (Some(old), Some(new)) => {
                                        old.target.version == new.target.version
                                            && old.target.size == new.target.size
                                    }
                                    _ => false,
                                };
                                if !same {
                                    self.eligibility = None;
                                }
                                self.release = release;
                                self.phase = UpdatePhase::Available { version };
                            }
                            CheckOutcome::Failed(detail) => {
                                log::warn!("检查更新失败: {detail}");
                                self.release = None;
                                self.eligibility = None;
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
                        self.release = None;
                        self.eligibility = None;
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
                            // 仅下载中可进入校验；取消后的迟到事件不得复活流程。
                            if matches!(self.phase, UpdatePhase::Downloading { .. }) {
                                if let Some(version) = self.current_version() {
                                    let next = UpdatePhase::Verifying { version };
                                    if next != self.phase {
                                        self.phase = next;
                                        changed = true;
                                    }
                                }
                            }
                        }
                        UpdateEventKind::Installing => {
                            // 仅下载/校验中可进入安装；其余阶段的迟到事件忽略。
                            if matches!(
                                self.phase,
                                UpdatePhase::Downloading { .. } | UpdatePhase::Verifying { .. }
                            ) {
                                if let Some(version) = self.current_version() {
                                    let next = UpdatePhase::Installing { version };
                                    if next != self.phase {
                                        self.phase = next;
                                        changed = true;
                                    }
                                }
                            }
                        }
                        UpdateEventKind::ExitRequested => {
                            // 交换已完成，无论之前是否取消都必须退出（无条件生效）。
                            if !self.exit_requested {
                                self.exit_requested = true;
                                changed = true;
                            }
                            done = true;
                            break;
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
                            break;
                        }
                    },
                    Ok(_) => {} // 旧 job 的迟到事件
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        // 工作线程无终态事件即退出：进行中的阶段按中断失败处理，
                        // 避免卡死在 Downloading 或让校验/安装永久不可关。
                        let busy = matches!(
                            self.phase,
                            UpdatePhase::Downloading { .. }
                                | UpdatePhase::Verifying { .. }
                                | UpdatePhase::Installing { .. }
                        );
                        if busy {
                            let version = self.current_version().unwrap_or_default();
                            let next = UpdatePhase::DownloadFailed {
                                version,
                                reason: ApplyError::Interrupted,
                            };
                            if next != self.phase {
                                self.phase = next;
                                changed = true;
                            }
                            log::warn!("更新工作线程异常退出(无终态事件)");
                        }
                        done = true;
                        break;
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
        self.release = None;
        self.eligibility = None;
        self.phase = UpdatePhase::Failed;
        log::warn!("检查更新工作线程启动失败: {detail}");
    }

    // —— 更新窗口 ——

    #[cfg(test)]
    pub fn open_window(&mut self) {
        self.window_open = true;
    }

    /// 标记打开并返回是否应做首次居中：进程内首次打开 true（记账），之后重开
    /// 只置前，保留用户拖动位置（与设置窗 `request_open` 同模式）。
    pub fn request_open(&mut self) -> bool {
        let was_open = self.window_open;
        self.window_open = true;
        let first_open = !was_open && !self.positioned_once;
        if first_open {
            self.positioned_once = true;
        }
        first_open
    }

    /// 是否有安装工作线程仍在收尾（取消后到终态事件前 UI 应禁用重试/安装）。
    pub fn job_active(&self) -> bool {
        self.job.is_some()
    }

    /// 安装线程启动失败：回到可重试的失败态（不保留已死的 job）。
    pub fn install_thread_spawn_failed(&mut self, detail: &str) {
        log::warn!("更新安装线程启动失败: {detail}");
        if matches!(self.phase, UpdatePhase::Downloading { .. }) {
            let version = self.current_version().unwrap_or_default();
            self.phase = UpdatePhase::DownloadFailed {
                version,
                reason: ApplyError::Interrupted,
            };
        }
        self.job = None;
    }

    /// 隐藏窗口（「稍后提醒」/外部动作）。
    pub fn hide_window(&mut self) {
        self.window_open = false;
    }

    /// 关闭窗口：下载中 = 取消并隐藏；校验/安装中 = 拒绝；其余 = 隐藏。
    ///
    /// 取消下载只置取消位并回到 `Available`；旧 job 保留到 worker 退出被
    /// `tick` 回收前，期间 [`UpdateState::begin_at`] 可能短暂拒绝。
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
        // 旧 job 尚未被 tick 回收（如取消后 worker 仍在校验/安装或尚未退出）：
        // 不得覆盖其接收端，否则两个工作线程会并发推进同一状态机。
        if self.job.is_some() {
            return None;
        }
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
        assert!(
            state.begin_download().is_none(),
            "取消后旧 job 仍存活时不得开始新下载"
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

        let (id, tx, _) = state.begin_download().unwrap();
        assert_eq!(state.close_window(), CloseResult::Cancelled);
        assert!(!state.window_open());
        assert_eq!(
            state.phase(),
            &UpdatePhase::Available {
                version: "2.9.0".into()
            }
        );
        // 旧 job 的取消终态事件到达并回收后，才能开始下一次下载。
        assert!(state.begin_download().is_none(), "旧 job 在途时拒绝新下载");
        tx.send(UpdateEvent {
            job: id,
            kind: UpdateEventKind::Failed(ApplyError::Cancelled),
        })
        .unwrap();
        assert!(!state.tick());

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

    #[test]
    fn job_disconnect_fails_interrupted_and_cancel_disconnect_stays_available() {
        let mut state = UpdateState::new(None);
        state.release = Some(release("2.9.0"));
        state.phase = UpdatePhase::Available {
            version: "2.9.0".into(),
        };
        let (_id, tx, _cancel) = state.begin_download().unwrap();
        drop(tx);
        assert!(state.tick());
        assert_eq!(
            state.phase(),
            &UpdatePhase::DownloadFailed {
                version: "2.9.0".into(),
                reason: ApplyError::Interrupted
            }
        );

        // 取消后 worker 退出：阶段已回到 Available，不改成中断失败。
        let mut state = UpdateState::new(None);
        state.release = Some(release("2.9.0"));
        state.phase = UpdatePhase::Available {
            version: "2.9.0".into(),
        };
        let (_id, tx, _cancel) = state.begin_download().unwrap();
        state.cancel_download();
        drop(tx);
        assert!(!state.tick(), "取消后断开不产生状态变化");
        assert_eq!(
            state.phase(),
            &UpdatePhase::Available {
                version: "2.9.0".into()
            }
        );
    }

    #[test]
    fn cancel_ignores_late_progress_and_stage_events_but_honors_exit() {
        let mut state = UpdateState::new(None);
        state.release = Some(release("2.9.0"));
        state.phase = UpdatePhase::Available {
            version: "2.9.0".into(),
        };
        let (id, tx, _cancel) = state.begin_download().unwrap();
        state.cancel_download();

        tx.send(UpdateEvent {
            job: id,
            kind: UpdateEventKind::Progress {
                received: 500,
                total: 1000,
            },
        })
        .unwrap();
        tx.send(UpdateEvent {
            job: id,
            kind: UpdateEventKind::Verifying,
        })
        .unwrap();
        tx.send(UpdateEvent {
            job: id,
            kind: UpdateEventKind::Installing,
        })
        .unwrap();
        assert!(!state.tick(), "取消后的迟到进度/阶段事件被忽略");
        assert_eq!(
            state.phase(),
            &UpdatePhase::Available {
                version: "2.9.0".into()
            }
        );

        // 交换已完成后的退出请求即使阶段已取消也必须生效。
        tx.send(UpdateEvent {
            job: id,
            kind: UpdateEventKind::ExitRequested,
        })
        .unwrap();
        assert!(state.tick());
        assert!(state.take_exit_requested());
        assert_eq!(
            state.phase(),
            &UpdatePhase::Available {
                version: "2.9.0".into()
            }
        );
    }

    #[test]
    fn eligibility_cache_retained_for_same_version_and_cleared_otherwise() {
        let mut state = UpdateState::new(None);
        state.release = Some(release("2.9.0"));
        state.phase = UpdatePhase::Available {
            version: "2.9.0".into(),
        };
        assert!(state.needs_eligibility());
        state.set_eligibility(Ok(()));
        assert!(!state.needs_eligibility());
        assert!(matches!(state.eligibility(), Some(Ok(()))));

        // 同版本重查：保留缓存。
        let tx = state.begin_at(Instant::now()).unwrap();
        tx.send(CheckOutcome::Available {
            version: "2.9.0".into(),
            release: Some(release("2.9.0")),
        })
        .unwrap();
        assert!(state.tick());
        assert!(matches!(state.eligibility(), Some(Ok(()))));

        // 版本变化：清空缓存。
        let tx = state.begin_at(Instant::now()).unwrap();
        tx.send(CheckOutcome::Available {
            version: "3.0.0".into(),
            release: Some(release("3.0.0")),
        })
        .unwrap();
        assert!(state.tick());
        assert!(state.eligibility().is_none());

        // 同版本但 release 为空：清空缓存。
        state.set_eligibility(Ok(()));
        let tx = state.begin_at(Instant::now()).unwrap();
        tx.send(CheckOutcome::Available {
            version: "3.0.0".into(),
            release: None,
        })
        .unwrap();
        assert!(state.tick());
        assert!(state.eligibility().is_none());

        // UpToDate：清空缓存。
        state.release = Some(release("3.0.0"));
        state.phase = UpdatePhase::Available {
            version: "3.0.0".into(),
        };
        state.set_eligibility(Ok(()));
        let tx = state.begin_at(Instant::now()).unwrap();
        tx.send(CheckOutcome::UpToDate).unwrap();
        assert!(state.tick());
        assert!(state.eligibility().is_none());
    }

    #[test]
    fn failed_check_clears_release_and_eligibility() {
        let t0 = Instant::now();
        let mut state = UpdateState::new(None);
        state.release = Some(release("2.9.0"));
        state.phase = UpdatePhase::Available {
            version: "2.9.0".into(),
        };
        state.set_eligibility(Ok(()));
        assert!(!state.needs_eligibility());

        let tx = state.begin_at(t0).unwrap();
        tx.send(CheckOutcome::Failed("network down".into()))
            .unwrap();
        assert!(state.tick_at(t0 + Duration::from_millis(1)));
        assert_eq!(state.phase(), &UpdatePhase::Failed);
        assert!(state.release().is_none(), "失败后不得残留旧 release");
        assert!(state.eligibility().is_none(), "失败后不得残留旧资格");
        assert!(!state.needs_eligibility());
    }

    #[test]
    fn check_rejected_while_job_active_or_installing() {
        let mut state = UpdateState::new(None);
        state.release = Some(release("2.9.0"));
        state.phase = UpdatePhase::Available {
            version: "2.9.0".into(),
        };
        let (id, tx, _cancel) = state.begin_download().unwrap();
        assert!(state.begin_at(Instant::now()).is_none(), "下载中不得重查");

        tx.send(UpdateEvent {
            job: id,
            kind: UpdateEventKind::Verifying,
        })
        .unwrap();
        assert!(state.tick());
        assert!(state.begin_at(Instant::now()).is_none(), "校验中不得重查");

        tx.send(UpdateEvent {
            job: id,
            kind: UpdateEventKind::Installing,
        })
        .unwrap();
        assert!(state.tick());
        assert!(state.begin_at(Instant::now()).is_none(), "安装中不得重查");

        // ExitRequested 后 job 已回收，仅靠 Installing 阶段本身也必须拒绝重查。
        tx.send(UpdateEvent {
            job: id,
            kind: UpdateEventKind::ExitRequested,
        })
        .unwrap();
        assert!(state.tick());
        assert!(matches!(state.phase(), UpdatePhase::Installing { .. }));
        assert!(
            state.begin_at(Instant::now()).is_none(),
            "安装中(job 已回收)不得重查"
        );
    }

    #[test]
    fn begin_download_rejected_while_cancelled_job_live() {
        let mut state = UpdateState::new(None);
        state.release = Some(release("2.9.0"));
        state.phase = UpdatePhase::Available {
            version: "2.9.0".into(),
        };
        let (id, tx, _cancel) = state.begin_download().unwrap();
        state.cancel_download();
        assert!(matches!(state.phase(), UpdatePhase::Available { .. }));
        // 取消只置位并回到 Available；worker 尚未给出终态前 job 仍存活。
        assert!(state.begin_download().is_none());
        assert_eq!(state.next_job_id, 2, "被拒绝的请求不得消耗 job 代号");

        tx.send(UpdateEvent {
            job: id,
            kind: UpdateEventKind::Failed(ApplyError::Cancelled),
        })
        .unwrap();
        assert!(!state.tick());
        let (id2, _tx2, _cancel2) = state.begin_download().expect("job 回收后可重试");
        assert!(id2 > id);
    }

    #[test]
    fn begin_download_rejected_outside_available_or_on_mismatch() {
        // Idle。
        let mut state = UpdateState::new(None);
        assert!(state.begin_download().is_none());

        // Checking。
        state.release = Some(release("2.9.0"));
        let _tx = state.begin_at(Instant::now()).unwrap();
        assert!(state.begin_download().is_none());

        // Available 但无安装包信息。
        let mut state = UpdateState::new(None);
        state.phase = UpdatePhase::Available {
            version: "2.9.0".into(),
        };
        assert!(state.begin_download().is_none());

        // 阶段版本与 release 目标版本不一致。
        let mut state = UpdateState::new(None);
        state.release = Some(release("2.9.0"));
        state.phase = UpdatePhase::Available {
            version: "2.8.0".into(),
        };
        assert!(state.begin_download().is_none());
        assert_eq!(
            state.phase(),
            &UpdatePhase::Available {
                version: "2.8.0".into()
            }
        );
    }

    #[test]
    fn progress_is_clamped() {
        let mut state = UpdateState::new(None);
        state.release = Some(release("2.9.0"));
        state.phase = UpdatePhase::Available {
            version: "2.9.0".into(),
        };
        let (id, tx, _cancel) = state.begin_download().unwrap();

        tx.send(UpdateEvent {
            job: id,
            kind: UpdateEventKind::Progress {
                received: 9000,
                total: 1000,
            },
        })
        .unwrap();
        assert!(state.tick());
        assert_eq!(
            state.phase(),
            &UpdatePhase::Downloading {
                received: 1000,
                total: 1000
            }
        );

        tx.send(UpdateEvent {
            job: id,
            kind: UpdateEventKind::Progress {
                received: 5,
                total: 0,
            },
        })
        .unwrap();
        assert!(state.tick());
        assert_eq!(
            state.phase(),
            &UpdatePhase::Downloading {
                received: 1,
                total: 1
            }
        );
    }

    #[test]
    fn close_window_hides_in_available_and_download_failed() {
        let mut state = UpdateState::new(None);
        state.release = Some(release("2.9.0"));
        state.phase = UpdatePhase::Available {
            version: "2.9.0".into(),
        };
        state.open_window();
        assert_eq!(state.close_window(), CloseResult::Hide);
        assert!(!state.window_open());

        state.phase = UpdatePhase::DownloadFailed {
            version: "2.9.0".into(),
            reason: ApplyError::Network,
        };
        state.open_window();
        assert_eq!(state.close_window(), CloseResult::Hide);
        assert!(!state.window_open());

        // hide_window / skipped_version 访问器。
        state.open_window();
        assert!(state.window_open());
        state.hide_window();
        assert!(!state.window_open());
        assert_eq!(state.skipped_version(), None);
        state.set_skipped_version(Some("2.9.0".into()));
        assert_eq!(state.skipped_version(), Some("2.9.0"));
    }

    #[test]
    fn request_open_centers_only_on_first_open_in_process() {
        let mut state = UpdateState::new(None);
        assert!(state.request_open(), "首次打开应居中");
        assert!(state.window_open());
        assert!(!state.request_open(), "已打开时再次入口不重新居中");
        state.hide_window();
        assert!(
            !state.request_open(),
            "关闭后重开沿用用户拖动位置，不重新居中"
        );
        assert!(state.window_open());
    }

    #[test]
    fn install_thread_spawn_failed_returns_retryable_failure() {
        let mut state = UpdateState::new(None);
        state.release = Some(release("2.9.0"));
        state.phase = UpdatePhase::Available {
            version: "2.9.0".into(),
        };
        let _job = state.begin_download().unwrap();
        assert!(state.job_active());
        state.install_thread_spawn_failed("spawn error");
        assert_eq!(
            state.phase(),
            &UpdatePhase::DownloadFailed {
                version: "2.9.0".into(),
                reason: ApplyError::Interrupted
            }
        );
        assert!(!state.job_active(), "失败后应释放死 job 允许重试");
        assert!(state.begin_download().is_some());
    }

    #[test]
    fn eligibility_cache_invalidated_when_same_version_size_changes() {
        let mut state = UpdateState::new(None);
        state.release = Some(release("2.9.0"));
        state.set_eligibility(Ok(()));
        let tx = state.begin_at(Instant::now()).unwrap();
        let mut same = release("2.9.0");
        tx.send(CheckOutcome::Available {
            version: "2.9.0".into(),
            release: Some(same.clone()),
        })
        .unwrap();
        assert!(state.tick());
        assert!(state.eligibility().is_some(), "同版本同大小保留资格缓存");

        let tx = state.begin_at(Instant::now()).unwrap();
        same.target.size = 2000;
        tx.send(CheckOutcome::Available {
            version: "2.9.0".into(),
            release: Some(same),
        })
        .unwrap();
        assert!(state.tick());
        assert!(
            state.eligibility().is_none(),
            "同版本但安装包大小变化须重新判定资格"
        );
    }
}
