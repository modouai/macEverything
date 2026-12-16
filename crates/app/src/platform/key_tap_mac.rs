//! 访达 ⌘X 剪切与 ⌘L 锁屏共用的键盘钩子运行时(macOS):会话级事件 tap 线程、
//! AX 焦点查询、键位翻译、前台观察者、剪贴板轮询与 X/V/Esc 决策、锁屏触发、HUD。
//!
//! 线程模型:
//! - tap 线程(常驻 runloop):拥有事件 tap。回调内只做原子读、键位/修饰键比对、
//!   一次同步 AX 焦点查询(0.1s 上限)、合成键;不读剪贴板内容、不取锁。
//! - 主线程:GUI、剪贴板、HUD、锁屏、前台观察者。
//!
//! SAFETY:raw FFI(事件 tap 经 cg_events、Carbon 键位翻译、私有锁屏符号)只在本
//! 模块 unsafe 块内;对外只暴露安全函数。
#![allow(non_upper_case_globals)]

use std::cell::RefCell;
use std::collections::HashSet;
use std::ffi::{c_char, c_void};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicPtr, AtomicU16, AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use objc2::rc::Retained;
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, ClassType, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSApplication, NSBackingStoreType, NSColor, NSEvent, NSFloatingWindowLevel, NSImage,
    NSImageView, NSModalResponseOK, NSOpenPanel, NSPasteboard, NSScreen, NSTextField, NSView,
    NSVisualEffectBlendingMode, NSVisualEffectMaterial, NSVisualEffectState, NSVisualEffectView,
    NSWindow, NSWindowCollectionBehavior, NSWindowStyleMask, NSWorkspace,
    NSWorkspaceDidActivateApplicationNotification,
};
use objc2_foundation::{
    NSActivityOptions, NSArray, NSBundle, NSNotification, NSObject, NSPoint, NSProcessInfo, NSRect,
    NSSize, NSString, NSURL,
};
use objc2_uniform_type_identifiers::UTTypeApplication;

use super::ax_ffi::{self, attr};
use super::cg_events;
use super::finder_cut::{
    self, CutPhase, FocusKind, KeyKind, Mods, PhaseTag, TapDecision, TickEvent, Tracker,
};
use super::lock_screen;
use super::KeyHookConfig;
use crate::settings::ExcludedApp;

/// 访达 ⌘X 剪切是否启用（开关 ∧ 授权，主线程写）。
static FINDER_CUT_ENABLED: AtomicBool = AtomicBool::new(false);
/// ⌘L 锁屏是否启用（开关 ∧ 授权，主线程写）。
static LOCK_ENABLED: AtomicBool = AtomicBool::new(false);
/// 前台是否访达（前台观察者写）。
static FRONT_FINDER: AtomicBool = AtomicBool::new(false);
/// 前台是否在 ⌘L 锁屏排除名单（前台观察者/配置同步写）。
static FRONT_EXCLUDED: AtomicBool = AtomicBool::new(false);
/// 前台访达 pid；非访达为 0。
static FRONT_PID: AtomicI32 = AtomicI32::new(0);
/// 剪切相位原子字(`CutPhase::pack`)。
static PHASE: AtomicU64 = AtomicU64::new(0);
/// 主线程解析出的 ⌘X / ⌘V / ⌘L 键码（tap 线程只读）。
static KEY_CUT: AtomicU16 = AtomicU16::new(finder_cut::KEY_X_ANSI);
static KEY_PASTE: AtomicU16 = AtomicU16::new(finder_cut::KEY_V_ANSI);
/// 主线程解析出的 ⌘L 键码（tap 线程只读）。
static KEY_LOCK: AtomicU16 = AtomicU16::new(finder_cut::KEY_L_ANSI);
/// 轮询链代际(重新剪切/消费时递增,旧链自行作废)。
static ARM_SEQ: AtomicU64 = AtomicU64::new(0);
/// tap 线程一次性启动闸。
static STARTED: AtomicBool = AtomicBool::new(false);
/// tap 是否已创建成功(授权延迟生效时用于重试)。
static TAP_OK: AtomicBool = AtomicBool::new(false);
/// 重试链是否在途(避免多次调度叠加多条重试链)。
static RETRY_ACTIVE: AtomicBool = AtomicBool::new(false);
/// tap 线程创建重试链是否在途(避免 spawn 失败后叠加多条重试链)。
static SPAWN_RETRY_ACTIVE: AtomicBool = AtomicBool::new(false);
static THREAD_SRC: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
static THREAD_RL: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
/// 探针模式(逐键日志;MCE_FINDER_CUT_PROBE=1 / MCE_LOCK_SCREEN_PROBE=1)。
static PROBE: AtomicBool = AtomicBool::new(false);

// 前台应用切换观察者(NSWorkspace 通知 → 更新前台 pid 与 tap 启用位)。
define_class!(
    // SAFETY:超类 NSObject 无子类化约束;无 ivars;方法签名与 AppKit 一致;无 Drop。
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MaceKeyTapObserver"]
    struct FrontObserver;

    impl FrontObserver {
        #[unsafe(method(appDidActivate:))]
        fn app_did_activate(&self, _notification: &NSNotification) {
            note_frontmost();
        }
    }

    unsafe impl NSObjectProtocol for FrontObserver {}
);

thread_local! {
    /// 观察者保活(主线程;通知中心持弱引用)。
    static FRONT_OBSERVER: RefCell<Option<Retained<FrontObserver>>> = const { RefCell::new(None) };
    /// App Nap 抑制 token(主线程)。
    static ACTIVITY: RefCell<Option<Retained<ProtocolObject<dyn NSObjectProtocol>>>> =
        const { RefCell::new(None) };
    /// 信号源保活(tap 线程)。
    static SOURCE: RefCell<Option<ax_ffi::AXRef>> = const { RefCell::new(None) };
    /// 主线程 arming 轮询链(一次剪切一条;seq 代际防止旧链回写)。
    static CHAIN: RefCell<Option<TickChain>> = const { RefCell::new(None) };
    /// HUD 窗口(主线程;淡出结束后释放)。
    static HUD: RefCell<Option<Hud>> = const { RefCell::new(None) };
    /// HUD 代际(显示中再次剪切时作废旧淡出链)。
    static HUD_SEQ: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// ⌘L 锁屏排除名单（主线程独占读写；运行时复用 `lock_screen::is_excluded`）。
    static LOCK_EXCLUDED: RefCell<Vec<ExcludedApp>> = const { RefCell::new(Vec::new()) };
}

struct TickChain {
    seq: u64,
    tracker: Tracker,
    last_gen: i64,
    last_count: usize,
}

/// 清空访达 ⌘X 剪切的在途状态(关开关/部分关闭/线程启动失败时)。
fn reset_cut_state() {
    PHASE.store(CutPhase::Idle.pack(), Ordering::SeqCst);
    ARM_SEQ.fetch_add(1, Ordering::SeqCst);
    CHAIN.with(|c| *c.borrow_mut() = None);
    hud_hide();
}

/// 同步全部键盘钩子配置（主线程；幂等）。返回 false = tap 线程未能就绪。
pub fn key_hooks_sync(cfg: KeyHookConfig) -> bool {
    let Some(mtm) = MainThreadMarker::new() else {
        log::warn!("key-tap: 非主线程 key_hooks_sync 调用");
        return false;
    };
    let finder_cut = cfg.finder_cut;
    let lock_screen = cfg.lock_screen;
    let excluded_count = cfg.lock_excluded.len();
    install_input_source_observer();
    refresh_keymap();
    install_observer(mtm);
    LOCK_EXCLUDED.with(|list| {
        let mut list = list.borrow_mut();
        *list = cfg
            .lock_excluded
            .into_iter()
            .map(|bundle_id| ExcludedApp {
                bundle_id,
                name: String::new(),
            })
            .collect();
    });
    // 先重算 FRONT_*（新排除名单已就位），再发布启用位，避免 tap 线程在
    // LOCK_ENABLED=true 与 FRONT_EXCLUDED 旧值之间的窗口期误判。
    refresh_front_atoms();
    FINDER_CUT_ENABLED.store(finder_cut, Ordering::SeqCst);
    LOCK_ENABLED.store(lock_screen, Ordering::SeqCst);
    if !finder_cut {
        reset_cut_state();
    }
    log::info!("key-tap: sync cut={finder_cut} lock={lock_screen} excluded={excluded_count}");
    let any = finder_cut || lock_screen;
    if any {
        let ok = spawn_thread();
        if !ok {
            log::warn!("key-tap: tap 线程启动失败,配置保留并按 1s 上限重试");
            maybe_schedule_spawn_retry();
            return false;
        }
        begin_activity();
        note_frontmost();
        maybe_schedule_retry();
        true
    } else {
        end_activity();
        note_frontmost(); // FRONT_* 重算并 signal tap 线程禁用 tap
        log::info!("key-tap: 已停用");
        true
    }
}

fn any_enabled() -> bool {
    FINDER_CUT_ENABLED.load(Ordering::SeqCst) || LOCK_ENABLED.load(Ordering::SeqCst)
}

/// 调度 tap 线程创建重试(主线程;1 秒一次,至多 attempts_left 次)。成功即
/// 补齐 activity/前台观察/后续 tap 重试;耗尽后关闭运行时并停 tap。
fn schedule_spawn_retry(attempts_left: u32) {
    if attempts_left == 0 {
        SPAWN_RETRY_ACTIVE.store(false, Ordering::SeqCst);
        return;
    }
    let Ok(when) = dispatch2::DispatchTime::try_from(Duration::from_secs(1)) else {
        SPAWN_RETRY_ACTIVE.store(false, Ordering::SeqCst);
        return;
    };
    let _ = dispatch2::DispatchQueue::main().after(when, move || {
        if !any_enabled() {
            SPAWN_RETRY_ACTIVE.store(false, Ordering::SeqCst);
            return;
        }
        if spawn_thread() {
            SPAWN_RETRY_ACTIVE.store(false, Ordering::SeqCst);
            begin_activity();
            note_frontmost();
            maybe_schedule_retry();
            log::info!("key-tap: tap 线程重试启动成功");
            return;
        }
        if attempts_left <= 1 {
            log::warn!("key-tap: tap 线程创建重试耗尽,关闭键盘钩子运行时");
            SPAWN_RETRY_ACTIVE.store(false, Ordering::SeqCst);
            FINDER_CUT_ENABLED.store(false, Ordering::SeqCst);
            LOCK_ENABLED.store(false, Ordering::SeqCst);
            reset_cut_state();
            end_activity();
            note_frontmost();
            return;
        }
        schedule_spawn_retry(attempts_left - 1);
    });
}

fn maybe_schedule_spawn_retry() {
    if SPAWN_RETRY_ACTIVE.swap(true, Ordering::SeqCst) {
        return;
    }
    schedule_spawn_retry(30);
}

/// 需要时启动授权延迟生效的重试链(tap 线程在、任一功能启用且 tap 未建)。
fn maybe_schedule_retry() {
    if TAP_OK.load(Ordering::SeqCst) || !any_enabled() {
        return;
    }
    if RETRY_ACTIVE.swap(true, Ordering::SeqCst) {
        return;
    }
    schedule_tap_retry(30);
}

/// 授权延迟生效的重试:唤醒 tap 线程重新 apply_tap_state,直到成功、停用或次数用完。
fn schedule_tap_retry(attempts_left: u32) {
    if attempts_left == 0 {
        log::warn!("key-tap: tap 创建重试耗尽;开关切换或重启 App 后重试");
        RETRY_ACTIVE.store(false, Ordering::SeqCst);
        return;
    }
    let Ok(when) = dispatch2::DispatchTime::try_from(Duration::from_secs(1)) else {
        RETRY_ACTIVE.store(false, Ordering::SeqCst);
        return;
    };
    let _ = dispatch2::DispatchQueue::main().after(when, move || {
        if TAP_OK.load(Ordering::SeqCst) || !any_enabled() {
            RETRY_ACTIVE.store(false, Ordering::SeqCst);
            return;
        }
        signal_tap_thread();
        schedule_tap_retry(attempts_left - 1);
    });
}

/// 访达 ⌘X 剪切探针（MCE_FINDER_CUT_PROBE=1；只开剪切功能）。
pub fn finder_cut_probe_start() {
    PROBE.store(true, Ordering::SeqCst);
    if !key_hooks_sync(KeyHookConfig {
        finder_cut: true,
        lock_screen: false,
        lock_excluded: Vec::new(),
    }) {
        log::warn!("finder-cut 探针: 运行时未就绪(未授权?)");
    } else {
        log::info!("finder-cut 探针已启动:逐键日志 + 焦点 role + 键位翻译对照");
    }
}

/// ⌘L 锁屏探针（MCE_LOCK_SCREEN_PROBE=1；只开锁屏功能）。
pub fn lock_screen_probe_start() {
    PROBE.store(true, Ordering::SeqCst);
    if !key_hooks_sync(KeyHookConfig {
        finder_cut: false,
        lock_screen: true,
        lock_excluded: Vec::new(),
    }) {
        log::warn!("lock-screen 探针: 运行时未就绪(未授权?)");
    } else {
        log::info!("lock-screen 探针已启动:逐键日志 + 锁屏触发");
    }
}

fn install_observer(mtm: MainThreadMarker) {
    FRONT_OBSERVER.with(|slot| {
        if slot.borrow().is_some() {
            return;
        }
        let obs = FrontObserver::alloc(mtm).set_ivars(());
        // SAFETY:主线程新分配、ivars 已置;未覆写 init。
        let obs: Retained<FrontObserver> = unsafe { msg_send![super(obs), init] };
        // SAFETY:已初始化实例;通知中心持弱引用,thread_local 保活。
        unsafe {
            NSWorkspace::sharedWorkspace()
                .notificationCenter()
                .addObserver_selector_name_object(
                    &obs,
                    objc2::sel!(appDidActivate:),
                    Some(NSWorkspaceDidActivateApplicationNotification),
                    None,
                );
        }
        *slot.borrow_mut() = Some(obs);
        log::info!("key-tap: 前台应用切换观察者已注册");
    });
}

/// 读前台应用并写 FRONT_PID/FRONT_FINDER/FRONT_EXCLUDED(主线程；不 signal)。
fn refresh_front_atoms() {
    let (pid, bundle, is_finder) = match NSWorkspace::sharedWorkspace().frontmostApplication() {
        Some(app) => {
            let bundle = app.bundleIdentifier().map(|b| b.to_string());
            let is_finder = bundle.as_deref() == Some("com.apple.finder");
            (app.processIdentifier(), bundle, is_finder)
        }
        None => (0, None, false),
    };
    let excluded =
        LOCK_EXCLUDED.with(|list| lock_screen::is_excluded(&list.borrow(), bundle.as_deref()));
    // 先写 pid 再写启用位(均 SeqCst):tap 线程不会看到 FRONT_FINDER=true 却配
    // 非访达 pid;非访达时 pid 恒写 0(M0 实机修订)。
    let finder_pid = if is_finder { pid } else { 0 };
    FRONT_PID.store(finder_pid, Ordering::SeqCst);
    FRONT_FINDER.store(is_finder, Ordering::SeqCst);
    FRONT_EXCLUDED.store(excluded, Ordering::SeqCst);
    if is_finder {
        log::debug!("key-tap: 前台访达 pid={pid}");
    }
}

fn note_frontmost() {
    refresh_front_atoms();
    refresh_keymap();
    maybe_schedule_retry();
    signal_tap_thread();
}

fn signal_tap_thread() {
    ax_ffi::signal_and_wake(
        THREAD_SRC.load(Ordering::SeqCst),
        THREAD_RL.load(Ordering::SeqCst),
    );
}

fn begin_activity() {
    ACTIVITY.with(|slot| {
        if slot.borrow().is_some() {
            return;
        }
        let token = NSProcessInfo::processInfo().beginActivityWithOptions_reason(
            NSActivityOptions::UserInitiatedAllowingIdleSystemSleep,
            &NSString::from_str("finder cut keeps its event tap responsive"),
        );
        *slot.borrow_mut() = Some(token);
        log::info!("finder-cut: App Nap 抑制已生效(userInitiatedAllowingIdleSystemSleep)");
    });
}

fn end_activity() {
    ACTIVITY.with(|slot| {
        if let Some(token) = slot.borrow_mut().take() {
            // SAFETY:token 与本进程 beginActivity 配对。
            unsafe { NSProcessInfo::processInfo().endActivity(&token) };
            log::info!("finder-cut: App Nap 抑制已结束");
        }
    });
}

fn spawn_thread() -> bool {
    if STARTED.swap(true, Ordering::SeqCst) {
        return true;
    }
    let (ready_tx, ready_rx) = mpsc::sync_channel::<bool>(1);
    let spawned = std::thread::Builder::new()
        .name("finder-cut-tap".to_owned())
        .spawn(move || run_loop_thread(ready_tx));
    match spawned {
        Ok(handle) => drop(handle),
        Err(err) => {
            log::error!("finder-cut: tap 线程创建失败: {err}");
            STARTED.store(false, Ordering::SeqCst);
            return false;
        }
    }
    match ready_rx.recv_timeout(Duration::from_secs(1)) {
        Ok(true) => true,
        Ok(false) => {
            log::error!("finder-cut: tap 线程初始化失败");
            STARTED.store(false, Ordering::SeqCst);
            false
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            log::error!("finder-cut: tap 线程握手前提前退出");
            STARTED.store(false, Ordering::SeqCst);
            false
        }
        Err(mpsc::RecvTimeoutError::Timeout) => {
            // 超时不复位 STARTED:线程可能仍然存活,复位会放进第二个 tap 线程。
            log::error!("finder-cut: tap 线程初始化超时(1s)");
            false
        }
    }
}

fn run_loop_thread(ready: mpsc::SyncSender<bool>) {
    let Some(src) = ax_ffi::signal_source_create(on_signal) else {
        log::error!("finder-cut: 信号源创建失败");
        let _ = ready.send(false);
        return;
    };
    ax_ffi::attach_signal_source(&src);
    let raw_src = src.raw();
    SOURCE.with(|c| *c.borrow_mut() = Some(src));
    // 先发布 RL 再发布 SRC:并发 signal_tap_thread 先读 SRC 后读 RL(SeqCst),
    // 不会看到新 SRC 却配到旧的 null RL。
    THREAD_RL.store(ax_ffi::current_runloop_raw(), Ordering::SeqCst);
    THREAD_SRC.store(raw_src, Ordering::SeqCst);
    // 初始同步:start() 里的 note_frontmost 发生在 THREAD_SRC 发布之前(信号空转),
    // 这里按已就位的原子建 tap 并设启用位。
    apply_tap_state();
    let _ = ready.send(true);
    log::info!("finder-cut: tap 线程就绪");
    ax_ffi::run_current_runloop();
    log::warn!("finder-cut: tap 线程 runloop 退出(不应发生)");
}

extern "C" fn on_signal(_info: *mut c_void) {
    apply_tap_state();
}

thread_local! {
    static TAP: RefCell<Option<cg_events::KeyboardTap>> = const { RefCell::new(None) };
    /// tap 当前实际启用态(tap 线程独占;仅经 `sync_tap_enable` 变更)。
    static TAP_ENABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static HELD: RefCell<HashSet<u16>> = RefCell::new(HashSet::new());
}

/// 启用态迁移:`None` = 状态已一致,不调用 `CGEventTapEnable`(避免对已禁用 tap
/// 重复 disable 再次触发 tapDisabledBy* 形成回环);`Some(v)` = 以 v 调用。
fn enable_transition(current: bool, want: bool) -> Option<bool> {
    (current != want).then_some(want)
}

/// 按目标启用态调整 tap;仅在与本地记录不一致时调用系统 enable。
fn sync_tap_enable(tap: &cg_events::KeyboardTap, want: bool) {
    let current = TAP_ENABLED.with(|e| e.get());
    if let Some(target) = enable_transition(current, want) {
        tap.enable(target);
        TAP_ENABLED.with(|e| e.set(target));
    }
}

fn tap_want() -> bool {
    let cut_on = FINDER_CUT_ENABLED.load(Ordering::SeqCst);
    let lock_on = LOCK_ENABLED.load(Ordering::SeqCst);
    (cut_on && FRONT_FINDER.load(Ordering::SeqCst))
        || (lock_on && !FRONT_EXCLUDED.load(Ordering::SeqCst))
}

fn apply_tap_state() {
    let any = any_enabled();
    let want = tap_want();
    TAP.with(|slot| {
        let mut slot = slot.borrow_mut();
        if any {
            if slot.is_none() {
                match cg_events::KeyboardTap::create(tap_callback) {
                    Some(tap) => {
                        tap.attach_to_current_runloop();
                        // attach_to_current_runloop 内部 enable(true):同步本地态,
                        // 随后由 sync_tap_enable 按 want 调整(可能立即 disable)。
                        TAP_ENABLED.with(|e| e.set(true));
                        *slot = Some(tap);
                        TAP_OK.store(true, Ordering::SeqCst);
                        log::info!("key-tap: 事件 tap 已创建");
                    }
                    None => log::warn!("key-tap: 事件 tap 创建失败(授权未生效?)"),
                }
            }
            if let Some(tap) = slot.as_ref() {
                sync_tap_enable(tap, want);
            }
            if !want {
                HELD.with(|h| h.borrow_mut().clear());
            }
        } else if let Some(tap) = slot.as_ref() {
            sync_tap_enable(tap, false);
            HELD.with(|h| h.borrow_mut().clear());
        } else {
            TAP_ENABLED.with(|e| e.set(false));
            HELD.with(|h| h.borrow_mut().clear());
        }
    });
}

extern "C" fn tap_callback(
    _proxy: *mut c_void,
    type_: u32,
    event: *mut c_void,
    _info: *mut c_void,
) -> *mut c_void {
    if cg_events::tap_disabled(type_) {
        // 系统已禁用 tap(超时/用户输入均有 tapDisabledBy*):先对齐本地态再重算。
        // want=false 时 sync_tap_enable 不会再次 disable,避免回环事件风暴。
        TAP_ENABLED.with(|e| e.set(false));
        let want = tap_want();
        apply_tap_state();
        if want {
            log::info!("key-tap: tap 被系统禁用,已重开");
        } else {
            log::info!("key-tap: tap 被系统禁用,保持停用");
        }
        return event;
    }
    if !FINDER_CUT_ENABLED.load(Ordering::SeqCst) && !LOCK_ENABLED.load(Ordering::SeqCst) {
        return event;
    }
    if cg_events::event_is_ours(event) {
        return event;
    }
    if PROBE.load(Ordering::SeqCst) {
        probe_log(type_, event);
    }
    if cg_events::is_key_down(type_) {
        on_key_down(event)
    } else if cg_events::is_key_up(type_) {
        on_key_up(event)
    } else {
        event
    }
}

fn on_key_up(event: *mut c_void) -> *mut c_void {
    let keycode = cg_events::event_keycode(event);
    let swallow = HELD.with(|h| h.borrow_mut().remove(&keycode));
    if swallow {
        std::ptr::null_mut()
    } else {
        event
    }
}

/// 首次按下/重复按下的处置(纯逻辑;非 held 的 autorepeat 是系统重复键,必须放行)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RepeatAction {
    /// 被处理键的自动重复:吞掉。
    Swallow,
    /// 正常首次按下(或漏 keyUp 后的新按下):进入决策。
    Process,
    /// 非 held 键的自动重复:原样放行。
    Pass,
}

fn keydown_repeat_action(held_contains: bool, autorepeat: bool) -> RepeatAction {
    match (held_contains, autorepeat) {
        (true, true) => RepeatAction::Swallow,
        (false, true) => RepeatAction::Pass,
        _ => RepeatAction::Process,
    }
}

fn on_key_down(event: *mut c_void) -> *mut c_void {
    let keycode = cg_events::event_keycode(event);
    let autorepeat = cg_events::event_autorepeat(event);
    let mut action = RepeatAction::Process;
    HELD.with(|h| {
        let mut held = h.borrow_mut();
        let contained = held.contains(&keycode);
        action = keydown_repeat_action(contained, autorepeat);
        if contained && !autorepeat {
            held.remove(&keycode); // 漏掉的 keyUp:按新的首次按下处理
        }
    });
    match action {
        RepeatAction::Swallow => return std::ptr::null_mut(),
        RepeatAction::Pass => return event,
        RepeatAction::Process => {}
    }

    let cut_on = FINDER_CUT_ENABLED.load(Ordering::SeqCst) && FRONT_FINDER.load(Ordering::SeqCst);
    let lock_on = LOCK_ENABLED.load(Ordering::SeqCst);
    if !cut_on && !lock_on {
        return event;
    }

    let mods = mods_from_flags(cg_events::event_flags(event));
    // 便宜的先判:修饰位不匹配直接放行——在访达里打字时不做查表、
    // 也不发 AX 查询。
    let kind = if mods.command_only() {
        let keymap = finder_cut::KeyMap {
            cut: KEY_CUT.load(Ordering::SeqCst),
            paste: KEY_PASTE.load(Ordering::SeqCst),
            lock: KEY_LOCK.load(Ordering::SeqCst),
        };
        let kind = finder_cut::classify_keycode(keymap, keycode);
        if kind == KeyKind::Other {
            return event;
        }
        // ⌘L 锁屏:全局路径,不做 AX 焦点查询。
        if lock_screen::lock_trigger(kind, mods, lock_on, FRONT_EXCLUDED.load(Ordering::SeqCst)) {
            HELD.with(|h| {
                h.borrow_mut().insert(keycode);
            });
            dispatch2::DispatchQueue::main().exec_async(lock_now);
            log::info!("key-tap: ⌘L → 锁屏");
            return std::ptr::null_mut();
        }
        if !cut_on || !matches!(kind, KeyKind::Cut | KeyKind::Paste) {
            return event;
        }
        kind
    } else if mods.bare() {
        if !cut_on || keycode != finder_cut::KEY_ESCAPE {
            return event;
        }
        KeyKind::Escape
    } else {
        return event;
    };

    let (tag, generation) = CutPhase::unpack(PHASE.load(Ordering::SeqCst));
    let generation_matches = tag == PhaseTag::Armed && pasteboard_generation() == generation;
    if tag == PhaseTag::Armed && !generation_matches {
        // 剪切已作废(剪贴板被别的复制作废):惰性收敛。
        PHASE.store(CutPhase::Idle.pack(), Ordering::SeqCst);
    }
    let phase = match tag {
        PhaseTag::Idle => CutPhase::Idle,
        PhaseTag::Arming => CutPhase::Arming {
            before: generation,
            started_ms: 0,
        },
        PhaseTag::Armed => CutPhase::Armed {
            generation,
            settle_until_ms: 0,
        },
    };
    // Paste/Esc 未 Armed 或代数已不符时恒为 Pass(decide_tap 只看文本焦点),无需 AX 往返。
    let focus_matters = matches!(phase, CutPhase::Armed { .. }) && generation_matches;
    if kind != KeyKind::Cut && !focus_matters {
        return event;
    }
    let focus = focus_kind();
    match finder_cut::decide_tap(phase, kind, mods, focus, generation_matches) {
        TapDecision::Pass => event,
        TapDecision::Cut => {
            HELD.with(|h| {
                h.borrow_mut().insert(keycode);
            });
            let seq = ARM_SEQ.fetch_add(1, Ordering::SeqCst) + 1;
            // 旧 Armed 代数在吞下 ⌘X 到 begin_arming 之间不得可用。
            PHASE.store(CutPhase::Idle.pack(), Ordering::SeqCst);
            dispatch2::DispatchQueue::main().exec_async(move || begin_arming(seq));
            std::ptr::null_mut()
        }
        TapDecision::Move => {
            HELD.with(|h| {
                h.borrow_mut().insert(keycode);
            });
            ARM_SEQ.fetch_add(1, Ordering::SeqCst);
            PHASE.store(CutPhase::Idle.pack(), Ordering::SeqCst);
            let pid = FRONT_PID.load(Ordering::SeqCst);
            if pid > 0 {
                cg_events::post_combo(
                    Some(pid),
                    cg_events::KEY_V,
                    cg_events::FLAG_CMD | cg_events::FLAG_ALT,
                );
            }
            log::info!("finder-cut: ⌘V → ⌥⌘V(移动)");
            std::ptr::null_mut()
        }
        TapDecision::Cancel => {
            // 设计 §3.6/§4:Esc 必须原样放行给访达(只通知主线程取消)。
            ARM_SEQ.fetch_add(1, Ordering::SeqCst);
            PHASE.store(CutPhase::Idle.pack(), Ordering::SeqCst);
            let expect = generation;
            dispatch2::DispatchQueue::main().exec_async(move || cancel_if_current(expect));
            log::info!("finder-cut: Esc 取消剪切");
            event
        }
    }
}

// —— 主线程:arming 轮询与取消 ——

fn begin_arming(seq: u64) {
    if ARM_SEQ.load(Ordering::SeqCst) != seq {
        return; // 期间又按了一次 ⌘X / 剪切已被消费:旧请求作废
    }
    let pid = FRONT_PID.load(Ordering::SeqCst);
    if !FINDER_CUT_ENABLED.load(Ordering::SeqCst) || pid <= 0 {
        PHASE.store(CutPhase::Idle.pack(), Ordering::SeqCst);
        CHAIN.with(|c| *c.borrow_mut() = None);
        return;
    }
    let generation = pasteboard_generation();
    let tracker = Tracker::start(super::monotonic_ms(), generation);
    PHASE.store(tracker.phase.pack(), Ordering::SeqCst);
    CHAIN.with(|chain| {
        *chain.borrow_mut() = Some(TickChain {
            seq,
            tracker,
            last_gen: generation,
            last_count: 0,
        });
    });
    cg_events::post_combo(Some(pid), cg_events::KEY_C, cg_events::FLAG_CMD);
    schedule_tick(seq, 10);
    log::info!("finder-cut: ⌘X → ⌘C(代数 {generation})");
}

/// 仅当 CHAIN 存的正是这条 seq 时才清:陈旧定时器不得抹掉较新的链。
fn clear_chain_if_seq(seq: u64) {
    CHAIN.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.as_ref().is_some_and(|c| c.seq == seq) {
            *slot = None;
        }
    });
}

fn schedule_tick(seq: u64, delay_ms: u64) {
    let Ok(when) = dispatch2::DispatchTime::try_from(Duration::from_millis(delay_ms)) else {
        log::warn!("finder-cut: 轮询定时器构造失败,放弃本次剪切观察");
        if ARM_SEQ.load(Ordering::SeqCst) == seq {
            PHASE.store(CutPhase::Idle.pack(), Ordering::SeqCst);
        }
        clear_chain_if_seq(seq);
        return;
    };
    let _ = dispatch2::DispatchQueue::main().after(when, move || tick(seq));
}

fn tick(seq: u64) {
    if ARM_SEQ.load(Ordering::SeqCst) != seq || !FINDER_CUT_ENABLED.load(Ordering::SeqCst) {
        clear_chain_if_seq(seq);
        return;
    }
    let generation = pasteboard_generation();
    let (event, keep_watching) = CHAIN.with(|slot| {
        let mut slot = slot.borrow_mut();
        let Some(chain) = slot.as_mut() else {
            return (None, false);
        };
        if chain.seq != seq {
            return (None, false);
        }
        if generation != chain.last_gen || chain.last_count == 0 {
            chain.last_gen = generation;
            chain.last_count = pasteboard_file_url_count();
        }
        let old_pack = chain.tracker.phase.pack();
        let event = chain
            .tracker
            .tick(super::monotonic_ms(), generation, chain.last_count);
        let new_pack = chain.tracker.phase.pack();
        // 条件发布:期间 tap 线程已改相位(Move/Cancel/Cut)→ 本链陈旧作废,
        // 不得把旧相位写回覆盖。
        let published = PHASE
            .compare_exchange(old_pack, new_pack, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok();
        let keep_watching = published && chain.tracker.watching;
        if !keep_watching {
            *slot = None; // 只清自己的链(上面已核对 chain.seq == seq)
        }
        let event = if published { event } else { None };
        (event, keep_watching)
    });
    match event {
        Some(TickEvent::Armed { count }) => {
            log::info!("finder-cut: 已剪切 {count} 项");
            hud_show_cut(count);
        }
        Some(TickEvent::Expired) => log::debug!("finder-cut: 未选中文件,剪切未生效"),
        None => {}
    }
    if keep_watching {
        schedule_tick(seq, 10);
    }
}

/// Esc 取消:代数相符才清空剪贴板(否则是别的复制,不得动)。
fn cancel_if_current(expected: i64) {
    if !FINDER_CUT_ENABLED.load(Ordering::SeqCst) {
        log::info!("finder-cut: 已停用,排队中的 Esc 取消不动剪贴板");
        return;
    }
    let pb = NSPasteboard::generalPasteboard();
    if pb.changeCount() as i64 != expected {
        log::info!("finder-cut: Esc 取消时剪贴板已被改动,不动剪贴板");
        return;
    }
    pb.clearContents();
    log::info!("finder-cut: 剪切已取消,剪贴板已清空");
    hud_show_cancelled();
}

// —— 主线程:HUD(原生无边框毛玻璃面板,淡入淡出) ——

struct Hud {
    window: Retained<NSWindow>,
    label: Retained<NSTextField>,
    icon: Option<Retained<NSImageView>>,
}

fn hud_show_cut(count: usize) {
    hud_show(crate::i18n::format::cut_hud(count));
}

fn hud_show_cancelled() {
    hud_show(crate::i18n::s().hud_cut_cancelled.to_owned());
}

/// 显示/更新 HUD 并按 `hud_schedule` 淡入淡出;不 makeKey、不激活 App。
fn hud_show(text: String) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let seq = HUD_SEQ.with(|s| {
        s.set(s.get() + 1);
        s.get()
    });
    let was_visible = HUD.with(|slot| {
        let mut slot = slot.borrow_mut();
        let hud = slot.get_or_insert_with(|| build_hud(mtm));
        let was_visible = hud.window.isVisible() && hud.window.alphaValue() > 0.0;
        hud.label.setStringValue(&NSString::from_str(&text));
        hud.label.sizeToFit();
        let padding = NSSize::new(22.0, 14.0);
        let icon_size = 16.0;
        let icon_gap = 8.0;
        let label_frame = hud.label.frame();
        let label_size = label_frame.size;
        let icon_extra = if hud.icon.is_some() {
            icon_size + icon_gap
        } else {
            0.0
        };
        let inner_height = label_size
            .height
            .max(if hud.icon.is_some() { icon_size } else { 0.0 });
        let size = NSSize::new(
            label_size.width + icon_extra + padding.width * 2.0,
            inner_height + padding.height * 2.0,
        );
        hud.window.setContentSize(size);
        if let Some(content) = hud.window.contentView() {
            content.setFrame(NSRect::new(NSPoint::new(0.0, 0.0), size));
        }
        if let Some(icon) = hud.icon.as_ref() {
            icon.setFrame(NSRect::new(
                NSPoint::new(
                    padding.width,
                    padding.height + (inner_height - icon_size) / 2.0,
                ),
                NSSize::new(icon_size, icon_size),
            ));
        }
        hud.label.setFrameOrigin(NSPoint::new(
            padding.width + icon_extra,
            padding.height + (inner_height - label_size.height) / 2.0,
        ));
        let (x, y) = finder_cut::hud_origin(screen_visible_frame(mtm), (size.width, size.height));
        hud.window.setFrameOrigin(NSPoint::new(x, y));
        hud.window
            .setAlphaValue(if was_visible { 1.0 } else { 0.0 });
        hud.window.orderFrontRegardless();
        was_visible
    });
    let schedule = finder_cut::hud_schedule();
    let len = schedule.len();
    for (index, (delay_ms, alpha)) in schedule.into_iter().enumerate() {
        // 首步 (0, 0.0) 是同步初值:已在上面按可见性设置,不再异步写入。
        if index == 0 {
            continue;
        }
        // 已在显示中再次弹 HUD:跳过淡入,保持常亮后直接进入停留与淡出。
        if was_visible && delay_ms < finder_cut::HUD_FADE_IN_MS {
            continue;
        }
        let terminal = finder_cut::hud_is_terminal_step(index, len);
        let Ok(when) = dispatch2::DispatchTime::try_from(Duration::from_millis(delay_ms)) else {
            continue;
        };
        let _ = dispatch2::DispatchQueue::main().after(when, move || {
            if HUD_SEQ.with(|s| s.get()) != seq {
                return;
            }
            HUD.with(|slot| {
                let slot = slot.borrow();
                if let Some(hud) = slot.as_ref() {
                    if terminal {
                        hud.window.setAlphaValue(0.0);
                        hud.window.orderOut(None);
                    } else {
                        hud.window.setAlphaValue(alpha as f64);
                    }
                }
            });
            if terminal {
                HUD.with(|slot| *slot.borrow_mut() = None);
            }
        });
    }
}

/// 立即隐藏并释放(关闭开关时用)。
fn hud_hide() {
    HUD_SEQ.with(|s| s.set(s.get() + 1));
    HUD.with(|slot| {
        if let Some(hud) = slot.borrow_mut().take() {
            hud.window.orderOut(None);
        }
    });
}

fn build_hud(mtm: MainThreadMarker) -> Hud {
    let label = NSTextField::labelWithString(&NSString::from_str(""), mtm);
    label.sizeToFit();
    // 用无边框 NSWindow 而非 NSPanel:早前实验里 NSPanel 构造会破坏毛玻璃材质
    // (vibrancy 不生效)。代价是该窗口在独立全屏 Space 里可能不显示(已加
    // FullScreenAuxiliary 尽量随附);这是已知限制。
    // SAFETY:主线程;标准构造,返回对象由 Retained 保活。
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(240.0, 46.0)),
            NSWindowStyleMask::Borderless,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    window.setOpaque(false);
    window.setBackgroundColor(Some(&NSColor::clearColor()));
    window.setHasShadow(true);
    window.setIgnoresMouseEvents(true);
    window.setLevel(NSFloatingWindowLevel);
    window.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::Transient
            | NSWindowCollectionBehavior::FullScreenAuxiliary,
    );
    let vib = NSVisualEffectView::new(mtm);
    vib.setMaterial(NSVisualEffectMaterial::HUDWindow);
    vib.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
    vib.setState(NSVisualEffectState::Active);
    vib.setWantsLayer(true);
    if let Some(layer) = vib.layer() {
        layer.setCornerRadius(10.0);
        layer.setMasksToBounds(true);
    }
    let icon = NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &NSString::from_str("scissors"),
        None,
    )
    .map(|image| NSImageView::imageViewWithImage(&image, mtm));
    if let Some(icon) = icon.as_ref() {
        icon.setFrame(NSRect::new(
            NSPoint::new(22.0, 14.0),
            NSSize::new(16.0, 16.0),
        ));
    }
    let vib_view: &NSView = &vib;
    if let Some(icon) = icon.as_ref() {
        vib_view.addSubview(icon);
    }
    vib_view.addSubview(&label);
    window.setContentView(Some(vib_view));
    Hud {
        window,
        label,
        icon,
    }
}

/// 鼠标所在屏的 visibleFrame(AppKit 全局坐标);查不到退化主屏/首屏。
fn screen_visible_frame(mtm: MainThreadMarker) -> (f64, f64, f64, f64) {
    let mouse = NSEvent::mouseLocation();
    let screens = NSScreen::screens(mtm);
    let mut chosen: Option<NSRect> = None;
    for screen in screens.iter() {
        let frame = screen.frame();
        if mouse.x >= frame.origin.x
            && mouse.x < frame.origin.x + frame.size.width
            && mouse.y >= frame.origin.y
            && mouse.y < frame.origin.y + frame.size.height
        {
            chosen = Some(screen.visibleFrame());
            break;
        }
    }
    let visible = chosen
        .or_else(|| NSScreen::mainScreen(mtm).map(|s| s.visibleFrame()))
        .unwrap_or(NSRect::new(
            NSPoint::new(0.0, 0.0),
            NSSize::new(1920.0, 1080.0),
        ));
    (
        visible.origin.x,
        visible.origin.y,
        visible.size.width,
        visible.size.height,
    )
}

/// 剪贴板里的文件 URL 数(主线程 arming 轮询用)。
fn pasteboard_file_url_count() -> usize {
    let pb = NSPasteboard::generalPasteboard();
    let classes = NSArray::from_slice(&[NSURL::class()]);
    // SAFETY:类数组只含 NSURL 类对象;options None = 不限定读取类型。
    let Some(objects) = (unsafe { pb.readObjectsForClasses_options(&classes, None) }) else {
        return 0;
    };
    objects
        .iter()
        .filter(|obj| {
            obj.downcast_ref::<NSURL>()
                .is_some_and(|url| url.isFileURL())
        })
        .count()
}

fn mods_from_flags(flags: u64) -> Mods {
    Mods {
        command: flags & cg_events::FLAG_CMD != 0,
        option: flags & cg_events::FLAG_ALT != 0,
        shift: flags & cg_events::FLAG_SHIFT != 0,
        control: flags & cg_events::FLAG_CTRL != 0,
    }
}

/// 探针:只记录,不改写事件(M0 阶段;Task 6 起同一条回调接决策)。
fn probe_log(type_: u32, event: *mut c_void) {
    if !cg_events::is_key_down(type_) {
        return;
    }
    let keycode = cg_events::event_keycode(event);
    let flags = cg_events::event_flags(event);
    let keymap = finder_cut::KeyMap {
        cut: KEY_CUT.load(Ordering::SeqCst),
        paste: KEY_PASTE.load(Ordering::SeqCst),
        lock: KEY_LOCK.load(Ordering::SeqCst),
    };
    let kind = finder_cut::classify_keycode(keymap, keycode);
    if kind == KeyKind::Other {
        return;
    }
    let started = std::time::Instant::now();
    // 锁屏与焦点无关：不触发 AX 查询。
    let focus_dbg = if kind == KeyKind::Lock {
        "-".to_owned()
    } else {
        format!("{:?}", focus_kind())
    };
    log::info!(
        "finder-cut 探针: keyDown code={keycode} flags={flags:#x} auto={} kind={kind:?} keymap=({},{},{}) focus={focus_dbg} pbgen={} ax={:?}",
        cg_events::event_autorepeat(event),
        keymap.cut,
        keymap.paste,
        keymap.lock,
        pasteboard_generation(),
        started.elapsed()
    );
}

/// AX 焦点分类。任何读取失败/超时一律按文本(放行)。
fn focus_kind() -> FocusKind {
    let pid = FRONT_PID.load(Ordering::SeqCst);
    if pid <= 0 {
        if PROBE.load(Ordering::SeqCst) {
            log::info!("finder-cut 探针: focus read failed reason=pid pid={pid}");
        }
        return FocusKind::Text;
    }
    let Some(app) = ax_ffi::app_element(pid) else {
        if PROBE.load(Ordering::SeqCst) {
            log::info!("finder-cut 探针: focus read failed reason=app_element pid={pid}");
        }
        return FocusKind::Text;
    };
    ax_ffi::set_messaging_timeout(&app, 0.1);
    let focused = match ax_ffi::copy_attr_err(&app, attr::FOCUSED_UI_ELEMENT) {
        Ok(el) => el,
        Err(err) => {
            if PROBE.load(Ordering::SeqCst) {
                log::info!(
                    "finder-cut 探针: focus read failed reason=copy_attr err={err} attr={} pid={pid}",
                    attr::FOCUSED_UI_ELEMENT
                );
            }
            return FocusKind::Text;
        }
    };
    ax_ffi::set_messaging_timeout(&focused, 0.1);
    let role = ax_ffi::attr_string(&focused, attr::ROLE);
    let settable = ax_ffi::attr_settable(&focused, attr::VALUE);
    if finder_cut::role_is_text(role.as_deref(), settable) {
        if PROBE.load(Ordering::SeqCst) {
            log::info!("finder-cut 探针: focus role={role:?} settable={settable}");
        }
        FocusKind::Text
    } else {
        FocusKind::NonText
    }
}

/// 当前剪贴板代数(NSPasteboard 未标注主线程限定;⌘V 判定在 tap 线程读)。
fn pasteboard_generation() -> i64 {
    NSPasteboard::generalPasteboard().changeCount() as i64
}

// —— 键位翻译(Carbon UCKeyTranslate:按住 ⌘ 时输入的字符) ——

#[link(name = "Carbon", kind = "framework")]
extern "C" {
    fn UCKeyTranslate(
        key_layout: *const c_void,
        virtual_key_code: u16,
        key_action: u16,
        modifier_key_state: u32,
        keyboard_type: u32,
        key_translate_options: u32,
        dead_key_state: *mut u32,
        max_string_length: usize,
        actual_string_length: *mut usize,
        unicode_string: *mut u16,
    ) -> i32;
    fn TISCopyCurrentKeyboardLayoutInputSource() -> *mut c_void;
    fn TISCopyCurrentASCIICapableKeyboardLayoutInputSource() -> *mut c_void;
    fn TISGetInputSourceProperty(src: *mut c_void, key: *const c_void) -> *const c_void;
    static kTISPropertyUnicodeKeyLayoutData: *const c_void;
    static kTISNotifySelectedKeyboardInputSourceChanged: *const c_void;
    fn LMGetKbdType() -> u8;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFDataGetBytePtr(data: *const c_void) -> *const u8;
    fn CFNotificationCenterGetDistributedCenter() -> *mut c_void;
    fn CFNotificationCenterAddObserver(
        center: *mut c_void,
        observer: *const c_void,
        callback: extern "C" fn(*mut c_void, *mut c_void, *const c_void, *mut c_void, *mut c_void),
        name: *const c_void,
        object: *const c_void,
        suspension_behavior: u32,
    );
}

const KUC_KEY_ACTION_DOWN: u16 = 0;
/// cmdKey(0x0100)>> 8:UCKeyTranslate 的修饰键状态口径。
const CMD_MODIFIER_STATE: u32 = 0x0100 >> 8;
/// kUCKeyTranslateNoDeadKeysMask = 1 << 0。
const KUC_NO_DEAD_KEYS: u32 = 1;

struct LayoutData {
    _source: InputSource,
    bytes: *const u8,
}

struct InputSource(*mut c_void);

impl Drop for InputSource {
    fn drop(&mut self) {
        // SAFETY:src 为 TISCopy* 返回的 +1 引用,由本包装独占,只释放一次。
        unsafe { ax_ffi::cf_release(self.0) };
    }
}

fn layout_data_from(src: *mut c_void) -> Option<LayoutData> {
    if src.is_null() {
        return None;
    }
    // SAFETY:src 为 TISCopy* 返回的 +1 引用,交 InputSource 独占并在 Drop
    // 释放一次;键位布局属性值归 input source 所有,bytes 生存期由
    // LayoutData._source 保证。
    unsafe {
        let source = InputSource(src);
        let prop = TISGetInputSourceProperty(src, kTISPropertyUnicodeKeyLayoutData);
        if prop.is_null() {
            return None;
        }
        let bytes = CFDataGetBytePtr(prop);
        if bytes.is_null() {
            return None;
        }
        Some(LayoutData {
            _source: source,
            bytes,
        })
    }
}

fn current_layout_data() -> Option<LayoutData> {
    // SAFETY:TIS 返回 +1 引用,由 layout_data_from 的 InputSource 接管。
    let current = unsafe { TISCopyCurrentKeyboardLayoutInputSource() };
    if let Some(data) = layout_data_from(current) {
        return Some(data);
    }
    // 当前源无 Unicode 键位布局数据(输入法等):回落 ASCII 可输入源。
    // SAFETY:同上。
    let ascii = unsafe { TISCopyCurrentASCIICapableKeyboardLayoutInputSource() };
    layout_data_from(ascii)
}

/// 主线程刷新键码表。macOS 27 的 TISGetInputSourceProperty 内部断言主队列
/// (dispatch_assert_queue)，tap 线程调用会 SIGTRAP；布局翻译全部留在主线程。
fn refresh_keymap() {
    let layout = current_layout_data();
    // SAFETY:LMGetKbdType 为无参 Carbon 查询;本函数仅在主线程调用。
    let kbd_type = u32::from(unsafe { LMGetKbdType() });
    let map = finder_cut::keymap_from_translator(|code| {
        layout
            .as_ref()
            .and_then(|data| translate_with_layout(data, code, kbd_type))
    });
    KEY_CUT.store(map.cut, Ordering::SeqCst);
    KEY_PASTE.store(map.paste, Ordering::SeqCst);
    KEY_LOCK.store(map.lock, Ordering::SeqCst);
    if PROBE.load(Ordering::SeqCst) {
        log::info!(
            "finder-cut 探针: keymap cut={} paste={} lock={}",
            map.cut,
            map.paste,
            map.lock
        );
    }
}

extern "C" fn on_input_source_changed(
    _center: *mut c_void,
    _observer: *mut c_void,
    _name: *const c_void,
    _object: *mut c_void,
    _info: *mut c_void,
) {
    dispatch2::DispatchQueue::main().exec_async(refresh_keymap);
}

/// 注册输入源切换观察者(主线程一次),同 app 内切布局也刷新键码表。
fn install_input_source_observer() {
    static INSTALLED: AtomicBool = AtomicBool::new(false);
    if INSTALLED.swap(true, Ordering::SeqCst) {
        return;
    }
    // SAFETY:回调为无捕获 C 函数指针；分布式中心单例；名称常量来自 HIToolbox。
    unsafe {
        CFNotificationCenterAddObserver(
            CFNotificationCenterGetDistributedCenter(),
            std::ptr::null(),
            on_input_source_changed,
            kTISNotifySelectedKeyboardInputSourceChanged,
            std::ptr::null(),
            4, // CFNotificationSuspensionBehaviorDeliverImmediately
        );
    }
    log::info!("finder-cut: 输入源变更观察者已注册");
}

/// 键码 → 按住 ⌘ 时输入的字符；布局读不到(中文输入法等)→ None(调用方回落 ANSI)。
fn translate_with_layout(layout: &LayoutData, keycode: u16, keyboard_type: u32) -> Option<char> {
    let mut dead: u32 = 0;
    let mut chars = [0u16; 4];
    let mut len: usize = 0;
    // SAFETY:布局字节指针由 layout 的 input source 保活;出参 dead/len/chars 均为
    // 本栈帧局部;max_string_length 取 chars.len() 与缓冲区容量一致。
    let status = unsafe {
        UCKeyTranslate(
            layout.bytes.cast(),
            keycode,
            KUC_KEY_ACTION_DOWN,
            CMD_MODIFIER_STATE,
            keyboard_type,
            KUC_NO_DEAD_KEYS,
            &mut dead,
            chars.len(),
            &mut len,
            chars.as_mut_ptr(),
        )
    };
    if status != 0 || len == 0 {
        return None;
    }
    let s = String::from_utf16(&chars[..len]).ok()?;
    s.chars().next()
}

// —— 锁屏(私有 API 优先,回退合成 ⌃⌘Q) ——

const DLOPEN_NOW: i32 = 2;

extern "C" {
    fn dlopen(filename: *const c_char, flag: i32) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

/// 锁屏（主线程）：优先私有 `login.framework` 的 `SACLockScreenImmediate`，
/// 不可用/返回非 0 时回退合成系统「锁定屏幕」快捷键 ⌃⌘Q。
/// 环境变量 `MCE_LOCK_FORCE_SYNTH=1` 强制走回退（M0 验证用）。
fn lock_now() {
    let force_synth = std::env::var("MCE_LOCK_FORCE_SYNTH").as_deref() == Ok("1");
    if !force_synth {
        // SAFETY:dlopen/dlsym 为 libSystem 标准接口;路径与符号名为静态字面量。
        match unsafe { sac_lock_screen_immediate() } {
            Some(0) => {
                log::info!("key-tap: 锁屏(SACLockScreenImmediate)");
                return;
            }
            Some(status) => {
                log::warn!("key-tap: SACLockScreenImmediate 返回 {status},回退合成 ⌃⌘Q");
            }
            None => {
                log::info!("key-tap: SACLockScreenImmediate 不可用,回退合成 ⌃⌘Q");
            }
        }
    }
    cg_events::post_combo(
        None,
        cg_events::KEY_Q,
        cg_events::FLAG_CMD | cg_events::FLAG_CTRL,
    );
    log::info!("key-tap: 锁屏(合成 ⌃⌘Q)");
}

/// 调 SACLockScreenImmediate；符号不可用返回 None，否则返回其 int 返回值。
unsafe fn sac_lock_screen_immediate() -> Option<i32> {
    use std::sync::OnceLock;
    static FN: OnceLock<usize> = OnceLock::new();
    let addr = *FN.get_or_init(|| unsafe {
        // SAFETY:路径与符号名为含 NUL 的静态 C 字符串('static 生命周期);
        // dlopen 句柄有意不 dlclose(进程生命周期内泄漏一次,可接受)。
        let handle = dlopen(
            c"/System/Library/PrivateFrameworks/login.framework/login".as_ptr(),
            DLOPEN_NOW,
        );
        if handle.is_null() {
            return 0;
        }
        // SAFETY:handle 为上一行 dlopen 返回的有效句柄;符号名为含 NUL 的静态 C 字符串。
        dlsym(handle, c"SACLockScreenImmediate".as_ptr()) as usize
    });
    if addr == 0 {
        return None;
    }
    // SAFETY:addr 来自 dlsym 且非 0;SACLockScreenImmediate 的 C 签名为无参返回 int,
    // 与 `extern "C" fn() -> i32` 匹配。
    let func: extern "C" fn() -> i32 = unsafe { std::mem::transmute(addr) };
    Some(func())
}

// —— 应用选择器(锁屏排除名单用) ——

/// 选一个 `.app` → (bundle ID, 显示名)；取消/非应用/无 bundle ID → None。
///
/// 须在主线程、且不在 winit 事件处理回调内调用：在 egui 绘制回调里直接
/// `NSOpenPanel::runModal()` 实测触发 winit 0.30.13 事件重入 panic
/// （event_handler.rs:135）；设置页调用点经主队列 `exec_async` 延后执行。
pub fn pick_application() -> Option<ExcludedApp> {
    let mtm = MainThreadMarker::new()?;
    NSApplication::sharedApplication(mtm).activate();
    let panel = NSOpenPanel::openPanel(mtm);
    panel.setCanChooseFiles(true);
    panel.setCanChooseDirectories(false);
    panel.setAllowsMultipleSelection(false);
    panel.setTreatsFilePackagesAsDirectories(false);
    // SAFETY:UTTypeApplication 为 UniformTypeIdentifiers 框架的进程生命周期静态量,只读借用。
    let app_type = unsafe { UTTypeApplication };
    panel.setAllowedContentTypes(&NSArray::from_slice(&[app_type]));
    // 默认定位到 /Applications（用户添加的通常是已安装应用）。
    let apps = NSURL::fileURLWithPath(&NSString::from_str("/Applications"));
    panel.setDirectoryURL(Some(&apps));
    let response = panel.runModal();
    if response != NSModalResponseOK {
        log::info!("应用选择器:未确认(response={response})");
        return None;
    }
    let Some(url) = panel.URL() else {
        log::warn!("应用选择器:已确认但未返回 URL");
        return None;
    };
    let Some(bundle) = NSBundle::bundleWithURL(&url) else {
        log::warn!("应用选择器:所选对象不是应用 bundle,忽略");
        return None;
    };
    let Some(bundle_id) = bundle.bundleIdentifier() else {
        log::warn!("应用选择器:所选对象无 bundle ID,忽略");
        return None;
    };
    let bundle_id = bundle_id.to_string();
    let raw_name = url
        .lastPathComponent()
        .map(|s| s.to_string())
        .unwrap_or_else(|| bundle_id.clone());
    let name = raw_name
        .strip_suffix(".app")
        .unwrap_or(&raw_name)
        .to_owned();
    log::info!("应用选择器:选中 {name} ({bundle_id})");
    Some(ExcludedApp { bundle_id, name })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 启用态迁移只在目标与当前不同时调用 enable;相同必须 None(避免重复 disable
    /// 触发 tapDisabledBy* 回环)。突变「!= 改 ==」或「恒 Some(want)」→ 必红。
    #[test]
    fn enable_transition_skips_redundant_calls() {
        assert_eq!(enable_transition(false, true), Some(true));
        assert_eq!(enable_transition(true, false), Some(false));
        assert_eq!(enable_transition(false, false), None);
        assert_eq!(enable_transition(true, true), None);
    }

    /// 重复键矩阵:held+auto 吞掉;非 held 的 autorepeat 一律放行(不得进入
    /// Cut/Move/Lock 决策);其余按首次按下处理。
    /// 突变「(false, true) 改回 Process」→ Pass 断言必红。
    #[test]
    fn keydown_repeat_action_matrix() {
        assert_eq!(
            keydown_repeat_action(true, true),
            RepeatAction::Swallow,
            "已吞键的自动重复一并吞掉"
        );
        assert_eq!(
            keydown_repeat_action(false, true),
            RepeatAction::Pass,
            "非 held 的自动重复必须原样放行"
        );
        assert_eq!(keydown_repeat_action(true, false), RepeatAction::Process);
        assert_eq!(keydown_repeat_action(false, false), RepeatAction::Process);
    }
}
