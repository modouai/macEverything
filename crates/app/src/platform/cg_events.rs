//! CGEvent 键盘合成(ADR-8 平台层):保存面板跳转的 ⌘⇧G/⌘V/Return。
//! 手写 FFI(objc2 系 CGEvent binding 的 feature 覆盖不足,直接声明 CoreGraphics
//! 符号;CGEventPostToPid 自 macOS 10.11 可用,面板服务进程投递行为为 M0
//! 实机验证点,失败回退全局 post 形态)。
//!
//! SAFETY 总纪律:对外只暴露安全封装(post_combo 参数全安全类型);raw FFI
//! 收敛在单一 unsafe 块。
#![allow(non_snake_case)]

use std::cell::Cell;
use std::ffi::c_void;

extern "C" {
    fn CGEventCreateKeyboardEvent(source: *mut c_void, keycode: u16, key_down: bool)
        -> *mut c_void;
    fn CGEventSetFlags(ev: *mut c_void, flags: u64);
    fn CGEventPost(tap: u32, ev: *mut c_void);
    fn CGEventPostToPid(pid: i32, ev: *mut c_void);
    // CFTypeRef = *const c_void(与 ax_ffi 同签名;extern 声明 crate 全局,签名不一致会触发
    // clashing_extern_declarations)。传 *mut c_void 实参自动协变到 *const。
    fn CFRelease(cf: *const c_void);
}

/// 事件 tap:kCGHIDEventTap = 0(系统注入层,面板可收)。
const TAP_HID: u32 = 0;
/// CGEventFlags 设备无关位(CGEventTypes.h → IOLLEvent.h NX_*MASK):
/// Shift = 0x0002_0000,Command = 0x0010_0000(0x02/0x10 是设备依赖位,系统不识别)。
pub const FLAG_SHIFT: u64 = 0x0002_0000;
pub const FLAG_CMD: u64 = 0x0010_0000;
/// HID keycode:kVK_ANSI_G = 0x05,V = 0x09,Return = 0x24。
pub const KEY_G: u16 = 0x05;
pub const KEY_V: u16 = 0x09;
pub const KEY_RETURN: u16 = 0x24;

/// 向指定进程投递一次组合键(keyDown+keyUp;flags 挂在事件上)。
/// pid = None 走全局 HID tap(不指定目标)。
///
/// pid 时效性契约:`pid` 须为当前面板宿主进程;进程退出后 pid 被回收复用时,
/// 组合键会送进无关进程——调用方负责以最新 pid 调用(接线层在每次跳转前取前台 pid)。
pub fn post_combo(pid: Option<i32>, keycode: u16, flags: u64) {
    // SAFETY:CGEventCreateKeyboardEvent 成功时为 +1 引用,归本调用所有;post
    // 不消费所有权(仅投递),故必须由本调用 CFRelease,否则泄漏——无悬垂路径。
    // 创建失败仅 OOM 级,与 ax_ffi 的 CFString 创建同先例,断言即熔断。
    unsafe {
        for down in [true, false] {
            let ev = CGEventCreateKeyboardEvent(std::ptr::null_mut(), keycode, down);
            assert!(
                !ev.is_null(),
                "CGEventCreateKeyboardEvent 失败(仅 OOM 级;与 ax_ffi CFString 创建同先例)"
            );
            CGEventSetFlags(ev, flags);
            CGEventSetIntegerValueField(ev, FIELD_SOURCE_USER_DATA, MARKER);
            match pid {
                Some(p) => CGEventPostToPid(p, ev),
                None => CGEventPost(TAP_HID, ev),
            }
            CFRelease(ev);
        }
    }
}

// —— 修饰位与键码常量(CGEventTypes.h / Events.h) ——
#[allow(dead_code)] // 后续任务接入
pub const FLAG_CTRL: u64 = 0x0004_0000;
#[allow(dead_code)] // 后续任务接入
pub const FLAG_ALT: u64 = 0x0008_0000;
/// 设备无关修饰位合计(Shift/Ctrl/Alt/Cmd)。Fn/CapsLock/NumericPad 位不在内;
/// 判定「恰好纯 ⌘」时上游按这些位放行。
#[allow(dead_code)] // 后续任务接入
pub const FLAG_MODS: u64 = FLAG_SHIFT | FLAG_CTRL | FLAG_ALT | FLAG_CMD;
#[allow(dead_code)] // 后续任务接入
pub const KEY_X: u16 = 0x07;
#[allow(dead_code)] // 后续任务接入
pub const KEY_C: u16 = 0x08;
#[allow(dead_code)] // 后续任务接入
pub const KEY_ESC: u16 = 0x35;
/// kVK_ANSI_Q(合成系统「锁定屏幕」快捷键 ⌃⌘Q 用)。
#[allow(dead_code)] // Task 5 锁屏回退路径消费
pub const KEY_Q: u16 = 0x0C;
/// 本进程合成事件标记(kCGEventSourceUserData);tap 回调据此放行自产事件。
pub const MARKER: i64 = 0x4D43_4558; // "MCEX"
pub const FIELD_KEYCODE: i32 = 9;
pub const FIELD_AUTOREPEAT: i32 = 8;
pub const FIELD_KEYBOARD_TYPE: i32 = 10;
pub const FIELD_SOURCE_USER_DATA: i32 = 42;
pub const EVENT_KEY_DOWN: u32 = 10;
pub const EVENT_KEY_UP: u32 = 11;
pub const TAP_SESSION: u32 = 1;
pub const TAP_HEAD_INSERT: u32 = 0;
pub const TAP_OPTION_DEFAULT: u32 = 0;
/// kCGEventTapDisabledByTimeout / kCGEventTapDisabledByUserInput。
const TAP_DISABLED_BY_TIMEOUT: u32 = u32::MAX - 1;
const TAP_DISABLED_BY_USER_INPUT: u32 = u32::MAX;

#[allow(dead_code)] // 后续任务接入
pub fn tap_disabled(type_: u32) -> bool {
    matches!(type_, TAP_DISABLED_BY_TIMEOUT | TAP_DISABLED_BY_USER_INPUT)
}
#[allow(dead_code)] // 后续任务接入
pub fn is_key_down(type_: u32) -> bool {
    type_ == EVENT_KEY_DOWN
}
#[allow(dead_code)] // 后续任务接入
pub fn is_key_up(type_: u32) -> bool {
    type_ == EVENT_KEY_UP
}

extern "C" {
    fn CGEventTapCreate(
        tap: u32,
        place: u32,
        options: u32,
        events_of_interest: u64,
        callback: CGEventTapCallBack,
        user_info: *mut c_void,
    ) -> *mut c_void;
    fn CGEventTapEnable(tap: *mut c_void, enable: bool);
    fn CGEventGetIntegerValueField(ev: *mut c_void, field: i32) -> i64;
    fn CGEventSetIntegerValueField(ev: *mut c_void, field: i32, value: i64);
    fn CGEventGetFlags(ev: *mut c_void) -> u64;
    fn CFMachPortCreateRunLoopSource(
        allocator: *mut c_void,
        port: *mut c_void,
        order: isize,
    ) -> *mut c_void;
    fn CFMachPortInvalidate(port: *mut c_void);
    fn CFRunLoopAddSource(rl: *mut c_void, src: *mut c_void, mode: *const c_void);
    #[allow(dead_code)] // 仅 KeyboardTap::drop 使用(类型后续任务接入)
    fn CFRunLoopRemoveSource(rl: *mut c_void, src: *mut c_void, mode: *const c_void);
}

/// tap 回调(C 函数指针;返回 NULL = 吞掉事件)。
pub type CGEventTapCallBack = extern "C" fn(
    proxy: *mut c_void,
    type_: u32,
    event: *mut c_void,
    user_info: *mut c_void,
) -> *mut c_void;

/// 会话级键盘事件 tap(keyDown + keyUp)。只能在创建它的线程 attach/使用
/// (裸指针非 Send,由类型系统保证)。
#[allow(dead_code)] // 后续任务接入
pub struct KeyboardTap {
    tap: *mut c_void,
    source: *mut c_void,
    /// 已挂载的 runloop(空 = 尚未 attach);Drop 时从同一 runloop 拆下 source。
    runloop: Cell<*mut c_void>,
}

#[allow(dead_code)] // 后续任务接入
impl KeyboardTap {
    /// 创建 tap + runloop source。无辅助功能授权时 CGEventTapCreate 返回空。
    pub fn create(callback: CGEventTapCallBack) -> Option<Self> {
        let mask = (1u64 << EVENT_KEY_DOWN) | (1u64 << EVENT_KEY_UP);
        // SAFETY:回调为无捕获 C 函数指针;掩码常量合法;user_info 未用传空。
        let tap = unsafe {
            CGEventTapCreate(
                TAP_SESSION,
                TAP_HEAD_INSERT,
                TAP_OPTION_DEFAULT,
                mask,
                callback,
                std::ptr::null_mut(),
            )
        };
        if tap.is_null() {
            return None;
        }
        // SAFETY:tap 为刚创建的 +1 CFMachPort 引用;source 创建失败路径由本函数
        // 失效并释放 tap,成功路径两者 +1 引用由 KeyboardTap 持有并在 Drop 平衡。
        let source = unsafe { CFMachPortCreateRunLoopSource(std::ptr::null_mut(), tap, 0) };
        if source.is_null() {
            // SAFETY:刚创建的 tap 未被任何 runloop 持有,直接失效并释放。
            unsafe {
                CFMachPortInvalidate(tap);
                CFRelease(tap);
            }
            return None;
        }
        Some(Self {
            tap,
            source,
            runloop: Cell::new(std::ptr::null_mut()),
        })
    }

    /// 挂到当前线程 runloop 并启用(必须在创建线程调用;重复调用幂等)。
    pub fn attach_to_current_runloop(&self) {
        if !self.runloop.get().is_null() {
            return; // 已挂载:幂等守卫
        }
        // SAFETY:source 为本对象持有;mode 为全局常量;当前线程 runloop。
        unsafe {
            let rl = super::ax_ffi::current_runloop_raw();
            CFRunLoopAddSource(rl, self.source, super::ax_ffi::default_mode_raw());
            self.runloop.set(rl);
        }
        self.enable(true);
    }

    pub fn enable(&self, enable: bool) {
        // SAFETY:tap 为本对象持有,进程内有效。
        unsafe { CGEventTapEnable(self.tap, enable) };
    }
}

impl Drop for KeyboardTap {
    fn drop(&mut self) {
        // SAFETY:create 成功路径取得 tap 与 source 两个 +1 引用,均由本对象
        // 平衡;attach 时 runloop 记录其指针且 source 已挂上,先拆 source 再
        // 释放(source 归本对象所有,runloop 只借);最后失效并释放 tap。
        unsafe {
            CGEventTapEnable(self.tap, false);
            let rl = self.runloop.get();
            if !rl.is_null() {
                CFRunLoopRemoveSource(rl, self.source, super::ax_ffi::default_mode_raw());
            }
            CFRelease(self.source);
            CFMachPortInvalidate(self.tap);
            CFRelease(self.tap);
        }
    }
}

#[allow(dead_code)] // 后续任务接入
pub fn event_keycode(ev: *mut c_void) -> u16 {
    // SAFETY:ev 为 tap 回调给的有效 CGEvent。
    unsafe { CGEventGetIntegerValueField(ev, FIELD_KEYCODE) as u16 }
}
#[allow(dead_code)] // 后续任务接入
pub fn event_autorepeat(ev: *mut c_void) -> bool {
    // SAFETY:同上。
    unsafe { CGEventGetIntegerValueField(ev, FIELD_AUTOREPEAT) != 0 }
}
#[allow(dead_code)] // 后续任务接入
pub fn event_keyboard_type(ev: *mut c_void) -> u32 {
    // SAFETY:同上。
    unsafe { CGEventGetIntegerValueField(ev, FIELD_KEYBOARD_TYPE) as u32 }
}
#[allow(dead_code)] // 后续任务接入
pub fn event_flags(ev: *mut c_void) -> u64 {
    // SAFETY:同上。
    unsafe { CGEventGetFlags(ev) }
}
#[allow(dead_code)] // 后续任务接入
pub fn event_is_ours(ev: *mut c_void) -> bool {
    // SAFETY:同上。
    unsafe { CGEventGetIntegerValueField(ev, FIELD_SOURCE_USER_DATA) == MARKER }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 常量按 CGEventTypes.h 钉住(flags 是设备无关位,键码是 ANSI 虚拟键码)。
    #[test]
    fn constants_match_core_graphics() {
        assert_eq!(FLAG_SHIFT, 0x0002_0000);
        assert_eq!(FLAG_CTRL, 0x0004_0000);
        assert_eq!(FLAG_ALT, 0x0008_0000);
        assert_eq!(FLAG_CMD, 0x0010_0000);
        assert_eq!(FLAG_MODS, FLAG_SHIFT | FLAG_CTRL | FLAG_ALT | FLAG_CMD);
        assert_eq!(KEY_X, 0x07);
        assert_eq!(KEY_C, 0x08);
        assert_eq!(KEY_V, 0x09);
        assert_eq!(KEY_Q, 0x0C);
        assert_eq!(KEY_ESC, 0x35);
        assert_eq!(FIELD_KEYCODE, 9);
        assert_eq!(FIELD_AUTOREPEAT, 8);
        assert_eq!(FIELD_KEYBOARD_TYPE, 10);
        assert_eq!(FIELD_SOURCE_USER_DATA, 42);
        assert_eq!(MARKER, 0x4D43_4558);
        assert_eq!(EVENT_KEY_DOWN, 10);
        assert_eq!(EVENT_KEY_UP, 11);
        assert_eq!(TAP_SESSION, 1);
        assert_eq!(TAP_HEAD_INSERT, 0);
        assert_eq!(TAP_OPTION_DEFAULT, 0);
    }

    /// 禁用通知与事件类型分类。突变「把其中一个 disabled 常量改错或从 matches! 去掉」→ 对应断言必红。
    #[test]
    fn event_type_helpers() {
        assert!(tap_disabled(u32::MAX - 1));
        assert!(tap_disabled(u32::MAX));
        assert!(!tap_disabled(EVENT_KEY_DOWN));
        assert!(is_key_down(EVENT_KEY_DOWN));
        assert!(is_key_up(EVENT_KEY_UP));
        assert!(!is_key_down(EVENT_KEY_UP));
    }
}
