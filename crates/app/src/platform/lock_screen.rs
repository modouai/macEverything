//! ⌘L 锁屏的跨平台纯逻辑：触发判定、排除名单操作、开关确认门。

use super::finder_cut::{KeyKind, Mods};
use crate::settings::ExcludedApp;

// 以下纯逻辑项由后续任务（运行时接线）消费；本提交仅有单测调用，逐项 allow 放行 dead_code。
#[allow(dead_code)]
pub fn lock_trigger(kind: KeyKind, mods: Mods, lock_enabled: bool, front_excluded: bool) -> bool {
    lock_enabled && !front_excluded && kind == KeyKind::Lock && mods.command_only()
}

#[allow(dead_code)]
pub fn is_excluded(list: &[ExcludedApp], bundle_id: Option<&str>) -> bool {
    bundle_id.is_some_and(|id| list.iter().any(|app| app.bundle_id == id))
}

#[allow(dead_code)]
pub fn add_excluded(list: &mut Vec<ExcludedApp>, app: ExcludedApp) -> bool {
    if app.bundle_id.trim().is_empty() || is_excluded(list, Some(&app.bundle_id)) {
        return false;
    }
    list.push(app);
    true
}

#[allow(dead_code)]
pub fn remove_excluded(list: &mut Vec<ExcludedApp>, bundle_id: &str) -> bool {
    let before = list.len();
    list.retain(|app| app.bundle_id != bundle_id);
    list.len() != before
}

#[allow(dead_code)]
pub fn requires_confirm(current: bool, requested: bool) -> bool {
    requested && !current
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(id: &str, name: &str) -> ExcludedApp {
        ExcludedApp {
            bundle_id: id.into(),
            name: name.into(),
        }
    }

    /// 触发矩阵：开关开、未排除、纯 ⌘、Lock 键才触发。
    /// 突变「去掉 !front_excluded」→ 第二条必红。
    #[test]
    fn lock_trigger_matrix() {
        let cmd = Mods {
            command: true,
            ..Mods::default()
        };
        assert!(lock_trigger(KeyKind::Lock, cmd, true, false));
        assert!(!lock_trigger(KeyKind::Lock, cmd, false, false), "开关关");
        assert!(
            !lock_trigger(KeyKind::Lock, cmd, true, true),
            "前台在排除名单"
        );
        assert!(
            !lock_trigger(KeyKind::Cut, cmd, true, false),
            "其它键不触发"
        );
        assert!(!lock_trigger(KeyKind::Other, cmd, true, false));
        for mods in [
            Mods {
                command: true,
                shift: true,
                ..Mods::default()
            },
            Mods {
                command: true,
                option: true,
                ..Mods::default()
            },
            Mods {
                command: true,
                control: true,
                ..Mods::default()
            },
            Mods {
                command: false,
                ..Mods::default()
            },
        ] {
            assert!(
                !lock_trigger(KeyKind::Lock, mods, true, false),
                "带其它修饰键不触发"
            );
        }
    }

    /// 排除名单增删去重与精确匹配；None/空白不排除。
    /// 突变「is_excluded 用 contains 子串」→ helper 断言必红。
    #[test]
    fn excluded_list_operations() {
        let mut list = Vec::new();
        assert!(add_excluded(&mut list, app("com.apple.Safari", "Safari")));
        assert!(
            !add_excluded(&mut list, app("com.apple.Safari", "Safari 2")),
            "重复忽略"
        );
        assert_eq!(list.len(), 1, "重复不追加");
        assert!(
            !add_excluded(&mut list, app("  ", "blank")),
            "空 bundle ID 拒绝"
        );
        assert!(is_excluded(&list, Some("com.apple.Safari")));
        assert!(
            !is_excluded(&list, Some("com.apple.Safari.helper")),
            "精确匹配"
        );
        let mut helpers = Vec::new();
        assert!(add_excluded(
            &mut helpers,
            app("com.apple.Safari.helper", "Safari Helper")
        ));
        assert!(
            !is_excluded(&helpers, Some("com.apple.Safari")),
            "短 id 不被长 id 子串命中"
        );
        assert!(!is_excluded(&list, None), "读不到 bundle ID 不排除");
        assert!(remove_excluded(&mut list, "com.apple.Safari"));
        assert!(list.is_empty());
        assert!(
            !remove_excluded(&mut list, "com.apple.Safari"),
            "不存在返回 false"
        );
    }

    /// 确认门：仅关→开弹确认。
    #[test]
    fn requires_confirm_only_on_off_to_on() {
        assert!(requires_confirm(false, true));
        assert!(!requires_confirm(false, false));
        assert!(!requires_confirm(true, true));
        assert!(!requires_confirm(true, false));
    }
}
