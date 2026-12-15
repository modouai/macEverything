//! 访达 ⌘X 剪切运行时(macOS):会话级事件 tap 线程、AX 焦点查询、键位翻译、
//! 前台观察者;Task 6 接入剪贴板轮询与 X/V/Esc 完整决策,HUD 见 Task 8。
//!
//! 线程模型:
//! - tap 线程(常驻 runloop):拥有事件 tap。回调内只做原子读、键位/修饰键比对、
//!   一次同步 AX 焦点查询(0.1s 上限)、合成键;不读剪贴板内容、不取锁。
//! - 主线程:GUI、剪贴板、HUD。
//!
//! SAFETY:raw FFI(事件 tap 经 cg_events、Carbon 键位翻译)只在本模块 unsafe
//! 块内;对外只暴露安全函数。
#![allow(non_upper_case_globals)]

use std::cell::RefCell;
use std::collections::HashSet;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicPtr, AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use objc2::rc::Retained;
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSPasteboard, NSWorkspace, NSWorkspaceDidActivateApplicationNotification};
use objc2_foundation::{NSActivityOptions, NSNotification, NSObject, NSProcessInfo, NSString};

use super::ax_ffi::{self, attr};
use super::cg_events;
use super::finder_cut::{self, classify_key, CutPhase, FocusKind, KeyKind};

/// 用户开关 ∧ 授权(主线程写)。
static ENABLED: AtomicBool = AtomicBool::new(false);
/// 前台是否访达(前台观察者写)。
static FRONT_FINDER: AtomicBool = AtomicBool::new(false);
/// 前台访达 pid；非访达为 0。
static FRONT_PID: AtomicI32 = AtomicI32::new(0);
/// 剪切相位原子字(`CutPhase::pack`)。
static PHASE: AtomicU64 = AtomicU64::new(0);
/// 轮询链代际(重新剪切/消费时递增,旧链自行作废)。
static ARM_SEQ: AtomicU64 = AtomicU64::new(0);
/// tap 线程一次性启动闸。
static STARTED: AtomicBool = AtomicBool::new(false);
/// tap 是否已创建成功(授权延迟生效时用于重试)。
static TAP_OK: AtomicBool = AtomicBool::new(false);
/// 重试链是否在途(避免多次调度叠加多条重试链)。
static RETRY_ACTIVE: AtomicBool = AtomicBool::new(false);
static THREAD_SRC: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
static THREAD_RL: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
/// 探针模式(逐键日志;MCE_FINDER_CUT_PROBE=1)。
static PROBE: AtomicBool = AtomicBool::new(false);

// 前台应用切换观察者(NSWorkspace 通知 → 更新前台 pid 与 tap 启用位)。
define_class!(
    // SAFETY:超类 NSObject 无子类化约束;无 ivars;方法签名与 AppKit 一致;无 Drop。
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MaceFinderCutObserver"]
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
}

/// 主线程调用:注册前台观察者、置启用、起 tap 线程、持 App Nap 抑制。
/// 返回 true = tap 线程已起(是否已建 tap 取决于授权与前台,失败按日志重试);
/// false = 线程创建/初始化失败。
pub fn start() -> bool {
    let Some(mtm) = MainThreadMarker::new() else {
        log::warn!("finder-cut: 非主线程 start 调用");
        return false;
    };
    install_observer(mtm);
    ENABLED.store(true, Ordering::SeqCst);
    note_frontmost();
    let ok = spawn_thread();
    if ok {
        begin_activity();
        maybe_schedule_retry();
    } else {
        ENABLED.store(false, Ordering::SeqCst);
    }
    ok
}

/// 需要时启动授权延迟生效的重试链(tap 线程在、启用中、访达前台且 tap 未建)。
fn maybe_schedule_retry() {
    if TAP_OK.load(Ordering::SeqCst)
        || !ENABLED.load(Ordering::SeqCst)
        || !FRONT_FINDER.load(Ordering::SeqCst)
    {
        return;
    }
    if RETRY_ACTIVE.swap(true, Ordering::SeqCst) {
        return;
    }
    schedule_tap_retry(30);
}

/// 授权延迟生效的重试:唤醒 tap 线程重新 apply_tap_state,直到成功、停用、
/// 离开访达或次数用完(离开访达期间不空烧次数,再回访达由 note_frontmost 重挂)。
fn schedule_tap_retry(attempts_left: u32) {
    if attempts_left == 0 {
        log::warn!("finder-cut: tap 创建重试耗尽;开关切换或重启 App 后重试");
        RETRY_ACTIVE.store(false, Ordering::SeqCst);
        return;
    }
    let Ok(when) = dispatch2::DispatchTime::try_from(Duration::from_secs(1)) else {
        RETRY_ACTIVE.store(false, Ordering::SeqCst);
        return;
    };
    let _ = dispatch2::DispatchQueue::main().after(when, move || {
        if TAP_OK.load(Ordering::SeqCst)
            || !ENABLED.load(Ordering::SeqCst)
            || !FRONT_FINDER.load(Ordering::SeqCst)
        {
            RETRY_ACTIVE.store(false, Ordering::SeqCst);
            return;
        }
        signal_tap_thread();
        schedule_tap_retry(attempts_left - 1);
    });
}

/// 主线程调用:停用(禁 tap、清相位、结束 App Nap 抑制)。tap 线程常驻不销毁。
pub fn stop() {
    if MainThreadMarker::new().is_none() {
        log::warn!("finder-cut: 非主线程 stop 调用");
        return;
    }
    ENABLED.store(false, Ordering::SeqCst);
    PHASE.store(CutPhase::Idle.pack(), Ordering::SeqCst);
    ARM_SEQ.fetch_add(1, Ordering::SeqCst);
    signal_tap_thread();
    end_activity();
    log::info!("finder-cut: 已停用");
}

/// 探针启动(MCE_FINDER_CUT_PROBE=1;开发取证,不进产品路径)。
pub fn probe_start() {
    PROBE.store(true, Ordering::SeqCst);
    if !start() {
        log::warn!("finder-cut 探针: tap 线程启动失败");
        return;
    }
    log::info!("finder-cut 探针线程已启动:逐键日志在访达前台生效 + 焦点 role + 键位翻译对照");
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
        log::info!("finder-cut: 前台应用切换观察者已注册");
    });
}

fn note_frontmost() {
    let (pid, is_finder) = match NSWorkspace::sharedWorkspace().frontmostApplication() {
        Some(app) => {
            let is_finder = app
                .bundleIdentifier()
                .is_some_and(|b| b.to_string() == "com.apple.finder");
            (app.processIdentifier(), is_finder)
        }
        None => (0, false),
    };
    // 先写 pid 再写启用位(均 SeqCst):tap 线程不会看到 FRONT_FINDER=true 却配
    // 非访达 pid;非访达时 pid 恒写 0。
    let finder_pid = if is_finder { pid } else { 0 };
    FRONT_PID.store(finder_pid, Ordering::SeqCst);
    FRONT_FINDER.store(is_finder, Ordering::SeqCst);
    if is_finder {
        log::debug!("finder-cut: 前台访达 pid={pid}");
        maybe_schedule_retry();
    }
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
    THREAD_SRC.store(raw_src, Ordering::SeqCst);
    THREAD_RL.store(ax_ffi::current_runloop_raw(), Ordering::SeqCst);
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
    static HELD: RefCell<HashSet<u16>> = RefCell::new(HashSet::new());
}

fn apply_tap_state() {
    let want = ENABLED.load(Ordering::SeqCst) && FRONT_FINDER.load(Ordering::SeqCst);
    TAP.with(|slot| {
        let mut slot = slot.borrow_mut();
        if want {
            if let Some(tap) = slot.as_ref() {
                tap.enable(true);
                TAP_OK.store(true, Ordering::SeqCst);
            } else {
                match cg_events::KeyboardTap::create(tap_callback) {
                    Some(tap) => {
                        tap.attach_to_current_runloop();
                        *slot = Some(tap);
                        TAP_OK.store(true, Ordering::SeqCst);
                        log::info!("finder-cut: 事件 tap 已创建(仅访达前台时启用)");
                    }
                    None => log::warn!("finder-cut: 事件 tap 创建失败(授权未生效?)"),
                }
            }
        } else if let Some(tap) = slot.as_ref() {
            tap.enable(false);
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
        TAP.with(|slot| {
            if let Some(tap) = slot.borrow().as_ref() {
                tap.enable(true);
            }
        });
        log::info!("finder-cut: tap 被系统禁用,已重开");
        return event;
    }
    if !ENABLED.load(Ordering::SeqCst) || !FRONT_FINDER.load(Ordering::SeqCst) {
        return event;
    }
    if cg_events::event_is_ours(event) {
        return event;
    }
    if PROBE.load(Ordering::SeqCst) {
        probe_log(type_, event);
    }
    event
}

/// 探针:只记录,不改写事件(M0 阶段;Task 6 起同一条回调接决策)。
fn probe_log(type_: u32, event: *mut c_void) {
    if !cg_events::is_key_down(type_) {
        return;
    }
    let keycode = cg_events::event_keycode(event);
    let flags = cg_events::event_flags(event);
    let translated = translate_char(keycode, cg_events::event_keyboard_type(event));
    let kind = classify_key(translated, keycode);
    if kind == KeyKind::Other {
        return;
    }
    let started = std::time::Instant::now();
    let focus = focus_kind();
    log::info!(
        "finder-cut 探针: keyDown code={keycode} flags={flags:#x} auto={} translated={translated:?} kind={kind:?} focus={focus:?} pbgen={} ax={:?}",
        cg_events::event_autorepeat(event),
        pasteboard_generation(),
        started.elapsed()
    );
}

/// AX 焦点分类。任何读取失败/超时一律按文本(放行)。
fn focus_kind() -> FocusKind {
    let pid = FRONT_PID.load(Ordering::SeqCst);
    if pid <= 0 {
        return FocusKind::Text;
    }
    let Some(app) = ax_ffi::app_element(pid) else {
        return FocusKind::Text;
    };
    ax_ffi::set_messaging_timeout(&app, 0.1);
    let Some(focused) = ax_ffi::copy_attr(&app, attr::FOCUSED_ELEMENT) else {
        return FocusKind::Text;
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
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFDataGetBytePtr(data: *const c_void) -> *const u8;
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

/// 键码 → 按住 ⌘ 时输入的字符;布局读不到(中文输入法等)→ None(调用方回落 ANSI)。
fn translate_char(keycode: u16, keyboard_type: u32) -> Option<char> {
    let layout = current_layout_data()?;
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
