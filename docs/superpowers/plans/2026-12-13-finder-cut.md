# 访达 ⌘X 剪切实施计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 在访达（含桌面）里让 ⌘X 剪切文件、⌘V 移动，带 HUD 确认与 Esc 取消；开关默认关闭，放在设置「实验」页。

**Architecture:** 会话级 CGEvent tap 只在访达前台启用：⌘X 吞掉并合成 ⌘C、主线程按剪贴板代数记「已剪切」；⌘V 吞掉并合成 ⌥⌘V，移动仍由 Finder 完成。决策全部是 `platform/finder_cut.rs` 里的纯逻辑（相位状态机、按键分类、HUD 时序），平台层 `finder_cut_mac.rs` 只做 I/O。设置行与授权流程复用保存面板目录助手那套。

**Tech Stack:** Rust（既有 workspace）、objc2/objc2-app-kit/objc2-foundation、手写 FFI（CoreGraphics 事件 tap、Carbon `UCKeyTranslate`）、dispatch2（主队列 / 定时）、既有 `ax_ffi`。

**设计文档:** `docs/superpowers/specs/2026-12-13-finder-cut-design.md`

**分支:** `feat/finder-cut`

> 2026-12-15 追加需求「⌘L 锁屏」的设计见 `docs/superpowers/specs/2026-12-15-cmd-l-lock-design.md`，实施计划见 `docs/superpowers/plans/2026-12-15-cmd-l-lock.md`（前置：本计划全部任务）。

---

## 通用约定

- app 包名是 `macEverything-app`（目录 `crates/app`）。单测：`cargo test -p macEverything-app <测试名>`。
- 每个任务结束跑三门禁：
  ```bash
  cargo fmt && cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
  ```
- 提交（作者固定 `modouai`，不改 git config）：
  ```bash
  git -c user.name=modouai -c user.email=zhaoyh603@163.com commit \
    -m "<type>(app): <标题>" -m "Co-Authored-By: Claude Opus 5 <noreply@anthropic.com>"
  ```
- 「突变验证」= 临时把实现改坏（按用例注释里写的那处），确认对应用例变红，再还原、重跑确认变绿。
- 只动 `crates/app`；engine / protocol / client / cli 零改动。
- 实机验证会真实改写剪贴板、真实移动文件：只用临时目录里的测试文件（`mkdir -p /tmp/mce-cut/...`），不要拿真实数据试。

---

### Task 1: 设置键 `finder_cut`

**Files:**
- Modify: `crates/app/src/settings.rs:49-66`（`SettingsFile`）
- Modify: `crates/app/src/settings.rs:73-84`（`Default`）
- Test: `crates/app/src/settings.rs`（tests 模块，`save_panel_assist_defaults_false_and_roundtrips` 之后）

- [ ] **Step 1: 写失败的测试**

在 `crates/app/src/settings.rs` 的 tests 模块里、`save_panel_assist_defaults_false_and_roundtrips` 之后追加：

```rust
    /// ⌘X 剪切为实验功能：默认关闭；缺字段读为 false；显式 true 往返保持。
    /// 突变「Default 改成 true」→ 第一条断言必红。
    #[test]
    fn finder_cut_defaults_false_and_roundtrips() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!SettingsFile::default().finder_cut, "Default 必须为 false");
        assert!(!load(dir.path()).finder_cut, "无文件 = 默认关闭");

        std::fs::write(path(dir.path()), "font_size = \"large\"\n").unwrap();
        let loaded = load(dir.path());
        assert!(!loaded.finder_cut, "缺字段必须默认关闭");

        let f = SettingsFile {
            finder_cut: true,
            ..SettingsFile::default()
        };
        save(dir.path(), &f).unwrap();
        let loaded = load(dir.path());
        assert!(loaded.finder_cut, "显式 true 保持");
        assert_eq!(loaded, f, "显式 true 完整往返");
    }
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p macEverything-app finder_cut_defaults_false_and_roundtrips`
Expected: 编译失败（`SettingsFile` 无 `finder_cut` 字段）。

- [ ] **Step 3: 加字段与默认值**

`SettingsFile` 中 `save_panel_assist` 字段之后加：

```rust
    /// 访达 ⌘X 剪切（实验功能，默认关闭）。依赖辅助功能权限；
    /// 未授权时运行时不启动（design §3.8）。无旧用户，缺字段按关闭处理。
    #[serde(default)]
    pub finder_cut: bool,
```

`impl Default for SettingsFile` 里 `save_panel_assist: false,` 之后加 `finder_cut: false,`。

- [ ] **Step 4: 运行确认通过**

Run: `cargo test -p macEverything-app finder_cut_defaults_false_and_roundtrips`
Expected: PASS。

- [ ] **Step 5: 补默认往返断言**

`defaults_roundtrip_and_corrupt` 里的 `let custom = SettingsFile { ... }` 字面量补 `finder_cut: false,`（否则编译失败）；`let f = SettingsFile::default()` 后的断言区补一行：

```rust
        assert!(!f.finder_cut);
```

- [ ] **Step 6: 三门禁 + 提交**

```bash
cargo fmt && cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
git add crates/app/src/settings.rs
git -c user.name=modouai -c user.email=zhaoyh603@163.com commit -m "feat(app): 设置键 finder_cut(默认关闭)" -m "Co-Authored-By: Claude Opus 5 <noreply@anthropic.com>"
```

---

### Task 2: i18n 文案与 HUD 文本

**Files:**
- Modify: `crates/app/src/i18n/catalog.rs:92-102`（保存面板助手文案块之后）
- Modify: `crates/app/src/i18n/format.rs`（`items()` 之后；tests 模块末尾）
- Test: 同文件 tests

- [ ] **Step 1: 写失败的测试**

`crates/app/src/i18n/format.rs` 的 tests 模块末尾追加：

```rust
    #[test]
    fn cut_hud_formats_in_both_languages() {
        with_lang(Lang::ZhHans, || {
            assert_eq!(cut_hud(3), "已剪切 3 个项目 · esc 取消");
            assert_eq!(cut_hud(1), "已剪切 1 个项目 · esc 取消");
        });
        with_lang(Lang::En, || {
            assert_eq!(cut_hud(3), "Cut 3 · esc to cancel");
            assert_eq!(cut_hud(1), "Cut 1 · esc to cancel");
        });
    }
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p macEverything-app cut_hud_formats_in_both_languages`
Expected: 编译失败（`cut_hud` 未定义）。

- [ ] **Step 3: 加文案与格式化函数**

`crates/app/src/i18n/catalog.rs` 的 `tray_panel_assist_auth` 之后加：

```rust
    // 访达 ⌘X 剪切（设置行 + 确认模态 + 托盘待授权 + HUD 取消文案）
    row_finder_cut: "⌘X 剪切" / "⌘X Cut",
    row_finder_cut_desc: "在访达中用 ⌘X 剪切文件，⌘V 时移动而不是拷贝。"
        / "Cut files in Finder with ⌘X; ⌘V then moves instead of copies.",
    finder_cut_enable_title: "开启访达 ⌘X 剪切？" / "Enable ⌘X Cut in Finder?",
    finder_cut_enable_message: "开启后，在访达里按 ⌘X 剪切文件，之后按 ⌘V 时移动而不是拷贝；文本框里的 ⌘X 仍是剪切文字。需要「设备控制和数据访问」权限，可在系统设置 → 隐私与安全性 → 设备控制和数据访问中随时关闭。"
        / "Once enabled, ⌘X in Finder cuts files and ⌘V moves instead of copies. ⌘X in a text field still cuts text. Requires \"Device Control and Data Access\" permission; you can turn it off in System Settings → Privacy & Security → Device Control and Data Access.",
    hud_cut_cancelled: "已取消剪切" / "Cut cancelled",
    tray_finder_cut_auth: "访达剪切待授权…" / "Finder Cut Needs Permission…",
    tray_auth_both: "2 项功能待授权…" / "2 Features Need Permission…",
```

`crates/app/src/i18n/format.rs` 的 `items()` 之后加：

```rust
/// ⌘X 剪切 HUD：“已剪切 3 个项目 · esc 取消” / “Cut 3 · esc to cancel”。
/// 英文不用 items 复数（避免 “Cut 1 items” 一类语法）；数字本身已足够。
pub fn cut_hud(n: usize) -> String {
    match lang() {
        Lang::ZhHans => format!("已剪切 {n} 个项目 · esc 取消"),
        Lang::En => format!("Cut {n} · esc to cancel"),
    }
}
```

- [ ] **Step 4: 运行确认通过**

Run: `cargo test -p macEverything-app cut_hud_formats_in_both_languages && cargo test -p macEverything-app entries_are_complete_and_placeholders_match`
Expected: 两条都 PASS（catalog 的占位符/空白校验自动覆盖新条目）。

- [ ] **Step 5: 提交**

```bash
cargo fmt
git add crates/app/src/i18n
git -c user.name=modouai -c user.email=zhaoyh603@163.com commit -m "feat(app): 访达 ⌘X 剪切 i18n 文案" -m "Co-Authored-By: Claude Opus 5 <noreply@anthropic.com>"
```

---

### Task 3: 纯逻辑模块 `platform/finder_cut.rs`

**Files:**
- Create: `crates/app/src/platform/finder_cut.rs`
- Modify: `crates/app/src/platform/mod.rs:27-30`（与 `panel_assist` 同处声明跨平台模块）

- [ ] **Step 1: 建模块骨架（签名 + todo!）**

新建 `crates/app/src/platform/finder_cut.rs`：

```rust
//! 访达 ⌘X 剪切的跨平台纯逻辑：相位状态机、按键分类、HUD 时序与定位。
//!
//! 平台层（`finder_cut_mac`）只做 I/O——事件 tap、AX、剪贴板、窗口；全部决策
//! 在这里，单测可在任意平台跑（与 `panel_assist` 同款）。

pub const COPY_TIMEOUT_MS: u64 = 2_000;
pub const SETTLE_MS: u64 = 500;
pub const KEY_X_ANSI: u16 = 0x07;
pub const KEY_C_ANSI: u16 = 0x08;
pub const KEY_V_ANSI: u16 = 0x09;
pub const KEY_ESCAPE: u16 = 0x35;
pub const HUD_FADE_IN_MS: u64 = 150;
pub const HUD_HOLD_MS: u64 = 1_200;
pub const HUD_FADE_OUT_MS: u64 = 250;
pub const HUD_STEP_MS: u64 = 25;
pub const HUD_TOP_INSET: f64 = 110.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyKind { Cut, Paste, Escape, Other }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Mods { pub command: bool, pub option: bool, pub shift: bool, pub control: bool }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusKind { Text, NonText }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhaseTag { Idle, Arming, Armed }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CutPhase {
    Idle,
    Arming { before: i64, started_ms: u64 },
    Armed { generation: i64, settle_until_ms: u64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TapDecision { Pass, Cut, Move, Cancel }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TickEvent { Armed { count: usize }, Expired }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tracker { pub phase: CutPhase, pub watching: bool }

pub fn classify_key(translated: Option<char>, keycode: u16) -> KeyKind { todo!() }
pub fn role_is_text(role: Option<&str>, value_settable: bool) -> bool { todo!() }
pub fn decide_tap(phase: CutPhase, kind: KeyKind, mods: Mods, focus: FocusKind, generation_matches: bool) -> TapDecision { todo!() }
pub fn hud_schedule() -> Vec<(u64, f32)> { todo!() }
pub fn hud_origin(visible: (f64, f64, f64, f64), size: (f64, f64)) -> (f64, f64) { todo!() }

impl Mods {
    pub fn command_only(self) -> bool { todo!() }
    pub fn bare(self) -> bool { todo!() }
}

impl CutPhase {
    pub fn tag(self) -> PhaseTag { todo!() }
    pub fn pack(self) -> u64 { todo!() }
    pub fn unpack(raw: u64) -> (PhaseTag, i64) { todo!() }
}

impl Tracker {
    pub fn idle() -> Self { todo!() }
    pub fn start(now_ms: u64, generation: i64) -> Self { todo!() }
    pub fn tick(&mut self, now_ms: u64, generation: i64, file_url_count: usize) -> Option<TickEvent> { todo!() }
}
```

`crates/app/src/platform/mod.rs` 在 `pub mod panel_assist;` 之前加：

```rust
/// 访达 ⌘X 剪切的跨平台纯逻辑（单测与 UI 接线层共用）。
pub mod finder_cut;
```

- [ ] **Step 2: 写完整测试并确认失败**

在 `finder_cut.rs` 末尾追加测试模块（本步只写测试，`todo!()` 仍在）：

```rust
#[cfg(test)]
mod tests {
    use super::*;

    /// 布局优先:按住 ⌘ 时输入的字符为 x/v 才命中。突变「只看 ANSI 键码」→
    /// Dvorak 行与俄文行必红。
    #[test]
    fn classify_key_prefers_layout_char() {
        // US:物理 0x07 打 x。
        assert_eq!(classify_key(Some('x'), KEY_X_ANSI), KeyKind::Cut);
        assert_eq!(classify_key(Some('v'), KEY_V_ANSI), KeyKind::Paste);
        // Dvorak:物理 0x0B 打 x,物理 0x07 打 q。
        assert_eq!(classify_key(Some('x'), 0x0B), KeyKind::Cut);
        assert_eq!(classify_key(Some('q'), KEY_X_ANSI), KeyKind::Other);
        // 俄文等非拉丁布局的 Command 层仍返回拉丁字符。
        assert_eq!(classify_key(Some('c'), KEY_C_ANSI), KeyKind::Other);
        // 布局读不到(中文输入法):回落 ANSI。
        assert_eq!(classify_key(None, KEY_X_ANSI), KeyKind::Cut);
        assert_eq!(classify_key(None, KEY_V_ANSI), KeyKind::Paste);
        assert_eq!(classify_key(None, 0x0B), KeyKind::Other);
        // Esc 恒 0x35,不参与字符比较。
        assert_eq!(classify_key(Some('x'), KEY_ESCAPE), KeyKind::Escape);
        assert_eq!(classify_key(None, KEY_ESCAPE), KeyKind::Escape);
    }

    /// AX 焦点分类:文本族 role 且 AXValue 可写才算文本;读不到 role 按文本(放行)。
    /// 突变「role 为 None 时返回 false」→ 第一断言必红。
    #[test]
    fn role_is_text_requires_settable_value() {
        assert!(role_is_text(None, false), "读不到 role 必须按文本放行");
        for role in ["AXTextField", "AXTextArea", "AXComboBox", "AXSearchField"] {
            assert!(role_is_text(Some(role), true), "{role} 可写 = 文本");
            assert!(!role_is_text(Some(role), false), "{role} 只读 = 非文本");
        }
        assert!(!role_is_text(Some("AXRow"), true), "列表行不是文本");
        assert!(!role_is_text(Some(""), true));
    }

    /// tap 判定全表:修饰键必须恰好匹配;文本焦点一律放行;Armed 还要求代数相符。
    /// 突变「忽略 focus 门」→ 文本行必红;「Armed 不看代数」→ 代数不符行必红。
    #[test]
    fn decide_tap_table() {
        let cmd = Mods { command: true, ..Mods::default() };
        let bare = Mods::default();
        let armed = CutPhase::Armed { generation: 7, settle_until_ms: 500 };
        let arming = CutPhase::Arming { before: 0, started_ms: 0 };
        let idle = CutPhase::Idle;

        for (phase, gen_ok) in [(idle, false), (arming, false), (armed, true)] {
            assert_eq!(decide_tap(phase, KeyKind::Cut, cmd, FocusKind::NonText, gen_ok), TapDecision::Cut, "⌘X 在非文本焦点恒为剪切(无论相位)");
        }
        assert_eq!(decide_tap(armed, KeyKind::Paste, cmd, FocusKind::NonText, true), TapDecision::Move);
        assert_eq!(decide_tap(armed, KeyKind::Paste, cmd, FocusKind::NonText, false), TapDecision::Pass, "代数不符 = 退化为普通粘贴");
        assert_eq!(decide_tap(arming, KeyKind::Paste, cmd, FocusKind::NonText, false), TapDecision::Pass, "未 armed 不转换");
        assert_eq!(decide_tap(idle, KeyKind::Paste, cmd, FocusKind::NonText, false), TapDecision::Pass);
        assert_eq!(decide_tap(armed, KeyKind::Escape, bare, FocusKind::NonText, true), TapDecision::Cancel);
        assert_eq!(decide_tap(armed, KeyKind::Escape, cmd, FocusKind::NonText, true), TapDecision::Pass, "⌘Esc 不取消");
        assert_eq!(decide_tap(armed, KeyKind::Escape, bare, FocusKind::NonText, false), TapDecision::Pass);
        assert_eq!(decide_tap(idle, KeyKind::Escape, bare, FocusKind::NonText, false), TapDecision::Pass);
        for kind in [KeyKind::Cut, KeyKind::Paste, KeyKind::Escape] {
            assert_eq!(decide_tap(armed, kind, cmd, FocusKind::Text, true), TapDecision::Pass, "文本焦点一律放行");
        }
        for mods in [
            Mods { command: true, shift: true, ..Mods::default() },
            Mods { command: true, option: true, ..Mods::default() },
            Mods { command: true, control: true, ..Mods::default() },
            Mods { command: false, ..Mods::default() },
        ] {
            assert_eq!(decide_tap(armed, KeyKind::Cut, mods, FocusKind::NonText, true), TapDecision::Pass, "带其它修饰键不命中");
        }
        assert_eq!(decide_tap(armed, KeyKind::Other, cmd, FocusKind::NonText, true), TapDecision::Pass);
    }

    /// 相位原子字往返:tag 与代数字段稳定(代数占低 56 位;changeCount 实际远小于此)。
    /// 突变「pack 高位错位」→ 往返必红。
    #[test]
    fn phase_pack_roundtrip() {
        for phase in [
            CutPhase::Idle,
            CutPhase::Arming { before: 42, started_ms: 100 },
            CutPhase::Armed { generation: 424_242, settle_until_ms: 600 },
            CutPhase::Armed { generation: (1 << 56) - 1, settle_until_ms: 0 },
        ] {
            let (tag, generation) = CutPhase::unpack(phase.pack());
            match phase {
                CutPhase::Idle => assert_eq!(tag, PhaseTag::Idle),
                CutPhase::Arming { before, .. } => {
                    assert_eq!(tag, PhaseTag::Arming);
                    assert_eq!(generation, before);
                }
                CutPhase::Armed { generation: g, .. } => {
                    assert_eq!(tag, PhaseTag::Armed);
                    assert_eq!(generation, g);
                }
            }
            assert_eq!(phase.tag(), tag);
        }
        assert_eq!(CutPhase::Idle.pack(), 0);
    }

    /// arming 轮询:变化且含文件 URL → Armed;其余保持;2s 超时 → Idle。
    /// 突变「去掉 file_url_count 门」→ 第二条必红;「超时改成 >」→ 边界行必红。
    #[test]
    fn tracker_arming_transitions() {
        let mut t = Tracker::start(1_000, 100);
        assert!(t.watching);
        assert_eq!(t.phase, CutPhase::Arming { before: 100, started_ms: 1_000 });
        assert_eq!(t.tick(1_500, 100, 0), None, "未变化");

        // 变化但没文件 URL(别的复制/数据未写入):继续等。
        assert_eq!(t.tick(1_600, 101, 0), None);
        assert_eq!(t.phase, CutPhase::Arming { before: 100, started_ms: 1_000 });

        // 变化且含 3 个文件 URL:armed,进入 settle。
        assert_eq!(t.tick(1_700, 102, 3), Some(TickEvent::Armed { count: 3 }));
        assert_eq!(t.phase, CutPhase::Armed { generation: 102, settle_until_ms: 2_200 });
        assert!(t.watching);

        // settle 窗内再次变化:更新代数,窗口不变。
        assert_eq!(t.tick(1_800, 103, 3), None);
        assert_eq!(t.phase, CutPhase::Armed { generation: 103, settle_until_ms: 2_200 });

        // settle 结束:停止观察(之后的失效留给 ⌘V/Esc 惰性判定)。
        assert_eq!(t.tick(2_200, 103, 3), None);
        assert!(!t.watching);
        assert_eq!(t.phase, CutPhase::Armed { generation: 103, settle_until_ms: 2_200 });

        // 超时:恰好 2s(idle 分支)。
        let mut t = Tracker::start(0, 5);
        assert_eq!(t.tick(1_999, 5, 0), None);
        assert!(t.watching);
        assert_eq!(t.tick(2_000, 5, 0), Some(TickEvent::Expired));
        assert_eq!(t.phase, CutPhase::Idle);
        assert!(!t.watching);
    }

    /// HUD 时间线:0 起淡入 150ms 到 1、停留 1.2s、250ms 淡出到 0;总长 1600ms。
    /// 突变「淡出步数少一步」→ 末项断言必红。
    #[test]
    fn hud_schedule_shape() {
        let plan = hud_schedule();
        assert_eq!(plan.first(), Some(&(0, 0.0)));
        assert_eq!(plan.last(), Some(&(1_600, 0.0)));
        assert_eq!(plan.len(), 1 + 6 + 10, "淡入 6 步 + 淡出 10 步");
        let (t150, a150) = plan[6];
        assert_eq!((t150, a150), (150, 1.0));
        for pair in plan.windows(2) {
            let (t0, a0) = pair[0];
            let (t1, a1) = pair[1];
            assert!(t1 > t0, "时刻严格递增");
            assert!((0.0..=1.0).contains(&a1));
            if a0 < 1.0 && t0 < 150 {
                assert!(a1 > a0, "淡入阶段 alpha 递增");
            }
        }
        assert!(plan[7..].windows(2).all(|w| w[1].1 <= w[0].1), "淡出阶段 alpha 不增");
    }

    /// HUD 定位:可见区水平居中、顶边距顶 110;越界钳回可见区。
    /// 突变「忽略 top inset」→ 第一条必红。
    #[test]
    fn hud_origin_centers_and_insets() {
        let visible = (0.0, 25.0, 1_440.0, 875.0); // AppKit 可见区
        let (x, y) = hud_origin(visible, (240.0, 46.0));
        assert_eq!(x, 600.0, "(1440-240)/2");
        assert_eq!(y, 25.0 + 875.0 - 110.0 - 46.0);
        // 窄屏:窗口比可见区宽 → 钳到左缘。
        let (x, _) = hud_origin((0.0, 0.0, 100.0, 400.0), (240.0, 46.0));
        assert_eq!(x, 0.0);
        // 矮屏:顶边距放不下 → 钳到可见区底缘。
        let (_, y) = hud_origin((0.0, 0.0, 800.0, 100.0), (240.0, 46.0));
        assert_eq!(y, 0.0);
    }
}
```

Run: `cargo test -p macEverything-app platform::finder_cut`
Expected: FAIL（`todo!()` panic）。

- [ ] **Step 3: 实现**

把 `finder_cut.rs` 中所有 `todo!()` 替换为：

```rust
pub fn classify_key(translated: Option<char>, keycode: u16) -> KeyKind {
    if keycode == KEY_ESCAPE {
        return KeyKind::Escape;
    }
    match translated {
        Some('x') => KeyKind::Cut,
        Some('v') => KeyKind::Paste,
        Some(_) => KeyKind::Other,
        None => match keycode {
            KEY_X_ANSI => KeyKind::Cut,
            KEY_V_ANSI => KeyKind::Paste,
            _ => KeyKind::Other,
        },
    }
}

pub fn role_is_text(role: Option<&str>, value_settable: bool) -> bool {
    let Some(role) = role else {
        return true; // 读不到按文本:宁可多放行,不可吃掉文字剪切
    };
    const TEXT_ROLES: [&str; 4] = ["AXTextField", "AXTextArea", "AXComboBox", "AXSearchField"];
    TEXT_ROLES.contains(&role) && value_settable
}

pub fn decide_tap(
    phase: CutPhase,
    kind: KeyKind,
    mods: Mods,
    focus: FocusKind,
    generation_matches: bool,
) -> TapDecision {
    if focus == FocusKind::Text {
        return TapDecision::Pass;
    }
    match kind {
        KeyKind::Cut if mods.command_only() => TapDecision::Cut,
        KeyKind::Paste if mods.command_only() => match phase {
            CutPhase::Armed { .. } if generation_matches => TapDecision::Move,
            _ => TapDecision::Pass,
        },
        KeyKind::Escape if mods.bare() => match phase {
            CutPhase::Armed { .. } if generation_matches => TapDecision::Cancel,
            _ => TapDecision::Pass,
        },
        _ => TapDecision::Pass,
    }
}

pub fn hud_schedule() -> Vec<(u64, f32)> {
    let mut out = Vec::with_capacity(17);
    out.push((0, 0.0));
    let mut t = HUD_STEP_MS;
    while t <= HUD_FADE_IN_MS {
        out.push((t, t as f32 / HUD_FADE_IN_MS as f32));
        t += HUD_STEP_MS;
    }
    let fade_start = HUD_FADE_IN_MS + HUD_HOLD_MS;
    let mut dt = HUD_STEP_MS;
    while dt <= HUD_FADE_OUT_MS {
        out.push((fade_start + dt, 1.0 - dt as f32 / HUD_FADE_OUT_MS as f32));
        dt += HUD_STEP_MS;
    }
    out
}

pub fn hud_origin(visible: (f64, f64, f64, f64), size: (f64, f64)) -> (f64, f64) {
    let (vx, vy, vw, vh) = visible;
    let (w, h) = size;
    let x = (vx + (vw - w) / 2.0).clamp(vx, (vx + vw - w).max(vx));
    let y = (vy + vh - HUD_TOP_INSET - h).clamp(vy, (vy + vh - h).max(vy));
    (x, y)
}

impl Mods {
    pub fn command_only(self) -> bool {
        self.command && !self.option && !self.shift && !self.control
    }
    pub fn bare(self) -> bool {
        !self.command && !self.option && !self.shift && !self.control
    }
}

const GEN_MASK: u64 = (1 << 56) - 1;

impl CutPhase {
    pub fn tag(self) -> PhaseTag {
        match self {
            CutPhase::Idle => PhaseTag::Idle,
            CutPhase::Arming { .. } => PhaseTag::Arming,
            CutPhase::Armed { .. } => PhaseTag::Armed,
        }
    }
    /// 共享原子字:高 8 位相位(0/1/2),低 56 位代数。
    pub fn pack(self) -> u64 {
        match self {
            CutPhase::Idle => 0,
            CutPhase::Arming { before, .. } => (1u64 << 56) | ((before as u64) & GEN_MASK),
            CutPhase::Armed { generation, .. } => (2u64 << 56) | ((generation as u64) & GEN_MASK),
        }
    }
    pub fn unpack(raw: u64) -> (PhaseTag, i64) {
        let tag = match raw >> 56 {
            1 => PhaseTag::Arming,
            2 => PhaseTag::Armed,
            _ => PhaseTag::Idle,
        };
        (tag, (raw & GEN_MASK) as i64)
    }
}

impl Tracker {
    pub fn idle() -> Self {
        Self { phase: CutPhase::Idle, watching: false }
    }
    pub fn start(now_ms: u64, generation: i64) -> Self {
        Self {
            phase: CutPhase::Arming { before: generation, started_ms: now_ms },
            watching: true,
        }
    }
    /// 一发剪贴板采样。返回 `Some(Armed)` 时调用方弹 HUD;`watching` 为 false
    /// 时不再排下一拍(之后的剪贴板变化在 ⌘V/Esc 时惰性核对)。
    pub fn tick(&mut self, now_ms: u64, generation: i64, file_url_count: usize) -> Option<TickEvent> {
        match self.phase {
            CutPhase::Idle => {
                self.watching = false;
                None
            }
            CutPhase::Arming { before, started_ms } => {
                if generation != before && file_url_count > 0 {
                    self.phase = CutPhase::Armed {
                        generation,
                        settle_until_ms: now_ms + SETTLE_MS,
                    };
                    Some(TickEvent::Armed { count: file_url_count })
                } else if now_ms.saturating_sub(started_ms) >= COPY_TIMEOUT_MS {
                    self.phase = CutPhase::Idle;
                    self.watching = false;
                    Some(TickEvent::Expired)
                } else {
                    None
                }
            }
            CutPhase::Armed { generation: g, settle_until_ms } => {
                if now_ms >= settle_until_ms {
                    self.watching = false;
                } else if generation != g {
                    self.phase = CutPhase::Armed { generation, settle_until_ms };
                }
                None
            }
        }
    }
}
```

- [ ] **Step 4: 运行确认通过 + 突变验证**

Run: `cargo test -p macEverything-app platform::finder_cut`
Expected: 6 个用例全 PASS。

突变验证（逐条做、做完还原）：
1. `classify_key` 改成只看键码 → `classify_key_prefers_layout_char` 红。
2. `role_is_text` 的 `None` 分支返回 false → 第一条断言红。
3. `decide_tap` 删掉 focus 门 → 文本行红。
4. `Tracker::tick` 去掉 `file_url_count > 0` → `tracker_arming_transitions` 第二条红。
5. `hud_schedule` 淡出循环改 `<` → 末项断言红。

- [ ] **Step 5: 三门禁 + 提交**

```bash
cargo fmt && cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
git add crates/app/src/platform/finder_cut.rs crates/app/src/platform/mod.rs
git -c user.name=modouai -c user.email=zhaoyh603@163.com commit -m "feat(app): 访达 ⌘X 剪切纯逻辑(相位状态机/按键分类/HUD 时序)" -m "Co-Authored-By: Claude Opus 5 <noreply@anthropic.com>"
```

---

### Task 4: 平台原语（cg_events 事件 tap + ax_ffi messaging timeout）

**Files:**
- Modify: `crates/app/src/platform/cg_events.rs`（全文）
- Modify: `crates/app/src/platform/ax_ffi.rs:34-126`（extern 块）与 `attr_settable` 之后
- Test: `crates/app/src/platform/cg_events.rs`（新增 tests 模块）

- [ ] **Step 1: 写失败的测试**

`crates/app/src/platform/cg_events.rs` 末尾追加：

```rust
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

    /// 禁用通知与事件类型分类。突变「把两个 disabled 常量写反」→ 首两条必红。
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
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p macEverything-app platform::cg_events`
Expected: 编译失败（常量未定义）。

- [ ] **Step 3: 扩展 cg_events.rs**

在原有 FFI 块后追加：

```rust
// —— 修饰位与键码常量(CGEventTypes.h / Events.h) ——
pub const FLAG_CTRL: u64 = 0x0004_0000;
pub const FLAG_ALT: u64 = 0x0008_0000;
/// 设备无关修饰位合计(判断「恰好纯 ⌘」用)。
pub const FLAG_MODS: u64 = FLAG_SHIFT | FLAG_CTRL | FLAG_ALT | FLAG_CMD;
pub const KEY_X: u16 = 0x07;
pub const KEY_C: u16 = 0x08;
pub const KEY_ESC: u16 = 0x35;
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

pub fn tap_disabled(type_: u32) -> bool {
    matches!(type_, TAP_DISABLED_BY_TIMEOUT | TAP_DISABLED_BY_USER_INPUT)
}
pub fn is_key_down(type_: u32) -> bool {
    type_ == EVENT_KEY_DOWN
}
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
    static kCFRunLoopDefaultMode: *const c_void;
}

/// tap 回调(C 函数指针;返回 NULL = 吞掉事件)。
pub type CGEventTapCallBack =
    extern "C" fn(proxy: *mut c_void, type_: u32, event: *mut c_void, user_info: *mut c_void)
        -> *mut c_void;

/// 会话级键盘事件 tap(keyDown + keyUp)。只能在创建它的线程 attach/使用
/// (裸指针非 Send,由类型系统保证)。
pub struct KeyboardTap {
    tap: *mut c_void,
    source: *mut c_void,
}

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
        // SAFETY:tap 为刚创建的 CFMachPort(+1);source 归本对象所有直至 invalidate。
        let source = unsafe { CFMachPortCreateRunLoopSource(std::ptr::null_mut(), tap, 0) };
        if source.is_null() {
            // SAFETY:刚创建的 tap 未被任何 runloop 持有,直接失效并释放。
            unsafe {
                CFMachPortInvalidate(tap);
                CFRelease(tap);
            }
            return None;
        }
        Some(Self { tap, source })
    }

    /// 挂到当前线程 runloop 并启用(必须在创建线程调用)。
    pub fn attach_to_current_runloop(&self) {
        // SAFETY:source 为本对象持有;mode 为全局常量;当前线程 runloop。
        unsafe {
            CFRunLoopAddSource(
                ax_ffi_current_runloop(),
                self.source,
                kCFRunLoopDefaultMode,
            );
        }
        self.enable(true);
    }

    pub fn enable(&self, enable: bool) {
        // SAFETY:tap 为本对象持有,进程内有效。
        unsafe { CGEventTapEnable(self.tap, enable) };
    }
}

/// 当前线程 runloop(避开 ax_ffi 的公开面;两者同源)。
fn ax_ffi_current_runloop() -> *mut c_void {
    extern "C" {
        fn CFRunLoopGetCurrent() -> *mut c_void;
    }
    // SAFETY:无参只读。
    unsafe { CFRunLoopGetCurrent() }
}

pub fn event_keycode(ev: *mut c_void) -> u16 {
    // SAFETY:ev 为 tap 回调给的有效 CGEvent。
    unsafe { CGEventGetIntegerValueField(ev, FIELD_KEYCODE) as u16 }
}
pub fn event_autorepeat(ev: *mut c_void) -> bool {
    // SAFETY:同上。
    unsafe { CGEventGetIntegerValueField(ev, FIELD_AUTOREPEAT) != 0 }
}
pub fn event_keyboard_type(ev: *mut c_void) -> u32 {
    // SAFETY:同上。
    unsafe { CGEventGetIntegerValueField(ev, FIELD_KEYBOARD_TYPE) as u32 }
}
pub fn event_flags(ev: *mut c_void) -> u64 {
    // SAFETY:同上。
    unsafe { CGEventGetFlags(ev) }
}
pub fn event_is_ours(ev: *mut c_void) -> bool {
    // SAFETY:同上。
    unsafe { CGEventGetIntegerValueField(ev, FIELD_SOURCE_USER_DATA) == MARKER }
}
```

并在既有 `post_combo` 的循环里、`CGEventSetFlags` 之后加一行标记（本进程合成的事件打标，tap 放行）：

```rust
            CGEventSetIntegerValueField(ev, FIELD_SOURCE_USER_DATA, MARKER);
```

`crates/app/src/platform/ax_ffi.rs` extern 块加：

```rust
    fn AXUIElementSetMessagingTimeout(el: AXUIElementRef, timeout_secs: f32) -> AXError;
```

在 `attr_settable` 之后加：

```rust
/// 设 AX 调用超时(秒)。Finder 忙时不让单次查询把 tap 回调拖长。
pub fn set_messaging_timeout(el: &AXRef, secs: f32) {
    // SAFETY:el 为存活 AX 元素;常数参数。
    unsafe { AXUIElementSetMessagingTimeout(el.raw(), secs) };
}

/// 释放一个 +1 的 CF 对象(跨模块 RAII 用;值为空则 no-op)。
/// SAFETY:调用方保证 p 为 +1 引用且此后不再使用。
pub unsafe fn cf_release(p: *mut c_void) {
    if p.is_null() {
        return;
    }
    CFRelease(p)
}
```

- [ ] **Step 4: 运行确认通过**

Run: `cargo test -p macEverything-app platform::cg_events && cargo test -p macEverything-app`
Expected: PASS(全量也要绿:post_combo 打标不影响既有行为)。

- [ ] **Step 5: 突变验证 + 提交**

突变：`tap_disabled` 只匹配其中一个常量 → `event_type_helpers` 红；还原。

```bash
cargo fmt && cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
git add crates/app/src/platform/cg_events.rs crates/app/src/platform/ax_ffi.rs
git -c user.name=modouai -c user.email=zhaoyh603@163.com commit -m "feat(app): 事件 tap 与 AX 超时原语" -m "Co-Authored-By: Claude Opus 5 <noreply@anthropic.com>"
```

---

### Task 5: 运行时骨架 `platform/finder_cut_mac.rs`

**Files:**
- Create: `crates/app/src/platform/finder_cut_mac.rs`
- Modify: `crates/app/src/platform/mod.rs:18-34`（模块声明）
- Modify: `crates/app/src/main.rs:97-101`（探针接线）

- [ ] **Step 1: 建模块（完整代码）**

新建 `crates/app/src/platform/finder_cut_mac.rs`（本任务只到「能起 tap、能查焦点、能翻字符、探针可记日志」；决策在 Task 6 接入）：

```rust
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
use objc2::{define_class, msg_send, AnyThread, ClassType, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSPasteboard, NSWorkspace, NSWorkspaceDidActivateApplicationNotification,
};
use objc2_foundation::{
    NSActivityOptions, NSNotification, NSObject, NSProcessInfo, NSString,
};

use super::ax_ffi::{self, attr};
use super::cg_events;
use super::finder_cut::{self, classify_key, CutPhase, FocusKind, KeyKind};

/// 用户开关 ∧ 授权(主线程写)。
static ENABLED: AtomicBool = AtomicBool::new(false);
/// 前台是否访达(前台观察者写)。
static FRONT_FINDER: AtomicBool = AtomicBool::new(false);
/// 前台访达 pid(0 = 无)。
static FRONT_PID: AtomicI32 = AtomicI32::new(0);
/// 剪切相位原子字(`CutPhase::pack`)。
static PHASE: AtomicU64 = AtomicU64::new(0);
/// 轮询链代际(重新剪切/消费时递增,旧链自行作废)。
static ARM_SEQ: AtomicU64 = AtomicU64::new(0);
/// tap 线程一次性启动闸。
static STARTED: AtomicBool = AtomicBool::new(false);
/// tap 是否已创建成功(授权延迟生效时用于重试)。
static TAP_OK: AtomicBool = AtomicBool::new(false);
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
/// 返回 false = tap 线程未能就绪(授权未生效/线程创建失败)。
pub fn start() -> bool {
    let Some(mtm) = MainThreadMarker::new() else {
        log::warn!("finder-cut: 非主线程 start 调用");
        return false;
    };
    install_observer(mtm);
    ENABLED.store(true, Ordering::SeqCst);
    begin_activity();
    note_frontmost();
    let ok = spawn_thread();
    if !ok {
        ENABLED.store(false, Ordering::SeqCst);
    } else if !TAP_OK.load(Ordering::SeqCst) {
        // 授权可能刚在系统设置里开好、对本进程尚未生效:主队列每秒重试,至多 30 次。
        schedule_tap_retry(30);
    }
    ok
}

/// 授权延迟生效的重试:唤醒 tap 线程重新 apply_tap_state,直到成功或次数用完。
fn schedule_tap_retry(attempts_left: u32) {
    if attempts_left == 0 {
        log::warn!("finder-cut: tap 创建重试耗尽;开关切换或重启 App 后重试");
        return;
    }
    let Ok(when) = dispatch2::DispatchTime::try_from(Duration::from_secs(1)) else {
        return;
    };
    let _ = dispatch2::DispatchQueue::main().after(when, move || {
        if TAP_OK.load(Ordering::SeqCst) || !ENABLED.load(Ordering::SeqCst) {
            return;
        }
        signal_tap_thread();
        schedule_tap_retry(attempts_left - 1);
    });
}

/// 主线程调用:停用(禁 tap、清相位、结束 App Nap 抑制)。tap 线程常驻不销毁。
pub fn stop() {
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
        log::warn!("finder-cut 探针: tap 线程未就绪(未授权?)");
        return;
    }
    log::info!("finder-cut 探针已启动:逐键日志 + 焦点 role + 键位翻译对照");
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
    FRONT_PID.store(pid, Ordering::SeqCst);
    FRONT_FINDER.store(is_finder, Ordering::SeqCst);
    if is_finder {
        log::debug!("finder-cut: 前台访达 pid={pid}");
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
        _ => {
            log::error!("finder-cut: tap 线程初始化失败");
            STARTED.store(false, Ordering::SeqCst);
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
    THREAD_SRC.store(src.raw(), Ordering::SeqCst);
    THREAD_RL.store(ax_ffi::current_runloop_raw(), Ordering::SeqCst);
    SOURCE.with(|c| *c.borrow_mut() = Some(src));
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
    let kind = classify_key(
        translate_char(keycode, cg_events::event_keyboard_type(event)),
        keycode,
    );
    if kind == KeyKind::Other {
        return;
    }
    let started = std::time::Instant::now();
    let focus = focus_kind();
    log::info!(
        "finder-cut 探针: keyDown code={keycode} flags={flags:#x} auto={} kind={kind:?} focus={focus:?} pbgen={} ax={:?}",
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
#[link(name = "CoreServices", kind = "framework")]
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

fn current_layout_data() -> Option<LayoutData> {
    // SAFETY:TIS 返回 +1 引用;属性值归 input source 所有,生存期由 InputSource 保证。
    unsafe {
        let mut src = TISCopyCurrentKeyboardLayoutInputSource();
        if src.is_null() {
            src = TISCopyCurrentASCIICapableKeyboardLayoutInputSource();
        }
        if src.is_null() {
            return None;
        }
        let source = InputSource(src);
        let prop = TISGetInputSourceProperty(src, kTISPropertyUnicodeKeyLayoutData);
        if prop.is_null() {
            return None;
        }
        let bytes = CFDataGetBytePtr(prop);
        if bytes.is_null() {
            return None;
        }
        Some(LayoutData { _source: source, bytes })
    }
}

/// 键码 → 按住 ⌘ 时输入的字符;布局读不到(中文输入法等)→ None(调用方回落 ANSI)。
fn translate_char(keycode: u16, keyboard_type: u32) -> Option<char> {
    let layout = current_layout_data()?;
    let mut dead: u32 = 0;
    let mut chars = [0u16; 4];
    let mut len: usize = 0;
    // SAFETY:布局字节指针由 layout 的 input source 保活;出参均为本栈帧指针。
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
```

`crates/app/src/platform/mod.rs` 在 `pub mod dialog_navigator;` 之后加：

```rust
#[cfg(target_os = "macos")]
pub mod finder_cut_mac;
```

并在 facade 末尾（`panel_assist_trusted` 之后）加：

```rust
/// 启动访达 ⌘X 剪切运行时(主线程;幂等)。false = tap 线程未就绪(未授权等)。
pub fn finder_cut_start() -> bool {
    #[cfg(target_os = "macos")]
    {
        finder_cut_mac::start()
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

/// 停用访达 ⌘X 剪切运行时(主线程;幂等)。
pub fn finder_cut_stop() {
    #[cfg(target_os = "macos")]
    {
        finder_cut_mac::stop();
    }
}

/// 探针启动(MCE_FINDER_CUT_PROBE=1;开发取证,不进产品路径)。
pub fn finder_cut_probe_start() {
    #[cfg(target_os = "macos")]
    {
        finder_cut_mac::probe_start();
    }
}
```

`crates/app/src/main.rs` 的 `MCE_PANEL_PROBE` 块之后加：

```rust
    // ⌘X 剪切 M0 探针:仅显式环境变量启用(逐键日志 + 焦点 role + 键位翻译)。
    if std::env::var("MCE_FINDER_CUT_PROBE").as_deref() == Ok("1") {
        platform::finder_cut_probe_start();
    }
```

- [ ] **Step 2: 编译与单测**

Run: `cargo test -p macEverything-app platform::finder_cut`
Expected: PASS（本任务无新增单测；编译通过即可，运行时行为留到 Task 6/7 实机）。

若编译报 `NSURL::class()` 类型不匹配：写成 `NSArray::<AnyClass>::from_slice(&[NSURL::class()])` 并补 `objc2::runtime::AnyClass` import。`HELD` 与 `Pasteboard` 在 Task 6 才接到决策，本任务已放在模块内，编译不会报未使用（探针与禁用分支都会读它）。

- [ ] **Step 3: 三门禁 + 提交**

```bash
cargo fmt && cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
git add crates/app/src/platform/finder_cut_mac.rs crates/app/src/platform/mod.rs crates/app/src/main.rs
git -c user.name=modouai -c user.email=zhaoyh603@163.com commit -m "feat(app): 访达 ⌘X 剪切运行时骨架(tap 线程/前台观察者/键位翻译)" -m "Co-Authored-By: Claude Opus 5 <noreply@anthropic.com>"
```

---

### Task 6: 剪贴板轮询与 X/V/Esc 完整决策

**Files:**
- Modify: `crates/app/src/platform/finder_cut_mac.rs`（在 Task 5 骨架上补决策）
- Test: 纯逻辑已在 Task 3 覆盖；本任务只做接线（实机验证在 Task 7）

- [ ] **Step 1: 补 import、主线程链状态与剪贴板辅助**

`finder_cut_mac.rs` 顶部两处 import 微调：

```rust
// objc2_app_kit:（不变）
// objc2_foundation:补 NSArray、NSURL（剪贴板文件 URL 计数用）
use objc2_foundation::{
    NSActivityOptions, NSArray, NSNotification, NSObject, NSProcessInfo, NSString, NSURL,
};
```

`super::finder_cut` 的 import 行替换为：

```rust
use super::finder_cut::{
    self, classify_key, CutPhase, FocusKind, KeyKind, Mods, PhaseTag, TapDecision, TickEvent,
    Tracker,
};
```

thread_local 区追加：

```rust
thread_local! {
    /// 主线程 arming 轮询链（一次剪切一条；seq 代际防止旧链回写）。
    static CHAIN: RefCell<Option<TickChain>> = const { RefCell::new(None) };
}
```

并加结构体与两个辅助函数：

```rust
struct TickChain {
    seq: u64,
    tracker: Tracker,
    last_gen: i64,
    last_count: usize,
}

/// 剪贴板里的文件 URL 数（主线程 arming 轮询用）。
fn pasteboard_file_url_count() -> usize {
    let pb = NSPasteboard::generalPasteboard();
    let classes = NSArray::from_slice(&[NSURL::class()]);
    // SAFETY:类数组只含 NSURL 类对象；options None = 不限定读取类型。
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
```

- [ ] **Step 2: tap 回调接入决策**

把 Task 5 的 `tap_callback` 中 `if PROBE...` 之后的 `event` 返回替换为：

```rust
    if cg_events::is_key_down(type_) {
        on_key_down(event)
    } else if cg_events::is_key_up(type_) {
        on_key_up(event)
    } else {
        event
    }
```

并在文件里加：

```rust
fn on_key_up(event: *mut c_void) -> *mut c_void {
    let keycode = cg_events::event_keycode(event);
    let swallow = HELD.with(|h| h.borrow_mut().remove(&keycode));
    if swallow {
        std::ptr::null_mut()
    } else {
        event
    }
}

fn on_key_down(event: *mut c_void) -> *mut c_void {
    let keycode = cg_events::event_keycode(event);
    let autorepeat = cg_events::event_autorepeat(event);
    let mut repeat_of_held = false;
    HELD.with(|h| {
        let mut held = h.borrow_mut();
        if held.contains(&keycode) {
            if autorepeat {
                repeat_of_held = true;
            } else {
                held.remove(&keycode); // 漏掉的 keyUp:按新的首次按下处理
            }
        }
    });
    if repeat_of_held {
        return std::ptr::null_mut();
    }

    let mods = mods_from_flags(cg_events::event_flags(event));
    // 便宜的先判:修饰位不匹配直接放行——在访达里打字时不做布局翻译、
    // 也不发 AX 查询(否则每个 x/v 键都会打一次 AX 往返)。
    let kind = if mods.command_only() {
        let kind = classify_key(
            translate_char(keycode, cg_events::event_keyboard_type(event)),
            keycode,
        );
        if !matches!(kind, KeyKind::Cut | KeyKind::Paste) {
            return event;
        }
        kind
    } else if mods.bare() {
        if keycode != finder_cut::KEY_ESCAPE {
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
        PhaseTag::Arming => CutPhase::Arming { before: generation, started_ms: 0 },
        PhaseTag::Armed => CutPhase::Armed { generation, settle_until_ms: 0 },
    };
    let focus = focus_kind();
    match finder_cut::decide_tap(phase, kind, mods, focus, generation_matches) {
        TapDecision::Pass => event,
        TapDecision::Cut => {
            HELD.with(|h| {
                h.borrow_mut().insert(keycode);
            });
            let seq = ARM_SEQ.fetch_add(1, Ordering::SeqCst) + 1;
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
            HELD.with(|h| {
                h.borrow_mut().insert(keycode);
            });
            ARM_SEQ.fetch_add(1, Ordering::SeqCst);
            PHASE.store(CutPhase::Idle.pack(), Ordering::SeqCst);
            let expect = generation;
            dispatch2::DispatchQueue::main().exec_async(move || cancel_if_current(expect));
            log::info!("finder-cut: Esc 取消剪切");
            std::ptr::null_mut()
        }
    }
}

// —— 主线程:arming 轮询与取消 ——

fn begin_arming(seq: u64) {
    if ARM_SEQ.load(Ordering::SeqCst) != seq {
        return; // 期间又按了一次 ⌘X / 剪切已被消费:旧请求作废
    }
    if !ENABLED.load(Ordering::SeqCst) || FRONT_PID.load(Ordering::SeqCst) <= 0 {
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
    let pid = FRONT_PID.load(Ordering::SeqCst);
    cg_events::post_combo(Some(pid), cg_events::KEY_C, cg_events::FLAG_CMD);
    schedule_tick(seq, 10);
    log::info!("finder-cut: ⌘X → ⌘C(代数 {generation})");
}

fn schedule_tick(seq: u64, delay_ms: u64) {
    let Ok(when) = dispatch2::DispatchTime::try_from(Duration::from_millis(delay_ms)) else {
        return;
    };
    let _ = dispatch2::DispatchQueue::main().after(when, move || tick(seq));
}

fn tick(seq: u64) {
    if ARM_SEQ.load(Ordering::SeqCst) != seq {
        return;
    }
    let generation = pasteboard_generation();
    let mut event = None;
    let mut keep_watching = false;
    CHAIN.with(|chain| {
        let mut chain = chain.borrow_mut();
        let Some(chain) = chain.as_mut() else {
            return;
        };
        if chain.seq != seq {
            return;
        }
        if generation != chain.last_gen || chain.last_count == 0 {
            chain.last_gen = generation;
            chain.last_count = pasteboard_file_url_count();
        }
        event = chain.tracker.tick(super::monotonic_ms(), generation, chain.last_count);
        PHASE.store(chain.tracker.phase.pack(), Ordering::SeqCst);
        keep_watching = chain.tracker.watching;
        if !keep_watching {
            *chain.borrow_mut() = None;
        }
    });
    match event {
        Some(TickEvent::Armed { count }) => log::info!("finder-cut: 已剪切 {count} 项"),
        Some(TickEvent::Expired) => log::debug!("finder-cut: 未选中文件,剪切未生效"),
        None => {}
    }
    if keep_watching {
        schedule_tick(seq, 10);
    }
}

/// Esc 取消:代数相符才清空剪贴板(否则是别的复制,不得动)。
fn cancel_if_current(expected: i64) {
    let pb = NSPasteboard::generalPasteboard();
    if pb.changeCount() as i64 != expected {
        log::info!("finder-cut: Esc 取消时剪贴板已被改动,不动剪贴板");
        return;
    }
    pb.clearContents();
    log::info!("finder-cut: 剪切已取消,剪贴板已清空");
}
```

注意 `chain.borrow_mut()` 里再 `borrow_mut` 会 panic：把「清空 slot」改成在闭包外用 `CHAIN.with(|c| *c.borrow_mut() = None)`（见 Step 3 的修正版）。以 Step 3 为准。

- [ ] **Step 3: 修正 tick 的借用与清空**

用下面这一版整体替换 Step 2 的 `fn tick`（RefCell 不能重入）：

```rust
fn tick(seq: u64) {
    if ARM_SEQ.load(Ordering::SeqCst) != seq {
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
        let event = chain.tracker.tick(super::monotonic_ms(), generation, chain.last_count);
        PHASE.store(chain.tracker.phase.pack(), Ordering::SeqCst);
        (event, chain.tracker.watching)
    });
    if !keep_watching {
        CHAIN.with(|slot| *slot.borrow_mut() = None);
    }
    match event {
        Some(TickEvent::Armed { count }) => log::info!("finder-cut: 已剪切 {count} 项"),
        Some(TickEvent::Expired) => log::debug!("finder-cut: 未选中文件,剪切未生效"),
        None => {}
    }
    if keep_watching {
        schedule_tick(seq, 10);
    }
}
```

同时在 `stop()` 里补 `CHAIN.with(|c| *c.borrow_mut() = None);`（清主线程轮询链）。

- [ ] **Step 4: 编译与三门禁**

Run: `cargo fmt && cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`
Expected: 全绿（无新增测试；行为在 Task 7 实机验证）。

- [ ] **Step 5: 提交**

```bash
git add crates/app/src/platform/finder_cut_mac.rs
git -c user.name=modouai -c user.email=zhaoyh603@163.com commit -m "feat(app): ⌘X/⌘V/Esc 决策接线(剪贴板代数与轮询链)" -m "Co-Authored-By: Claude Opus 5 <noreply@anthropic.com>"
```

---

### Task 7: M0 实机探针与结论记录

**Files:**
- Create: `docs/superpowers/specs/2026-12-13-finder-cut-probe-findings.md`

本任务需要真机配合（人工在 Finder 里按快捷键）。执行者：在用户机器上跑 `MCE_FINDER_CUT_PROBE=1` 的 dev 构建，按清单逐项操作，把日志里的事实写进 findings 文档；任何一项不成立，回到设计文档修订，不入 Task 8+。

- [ ] **Step 1: 启动探针**

```bash
cargo build -p macEverything-app
MCE_APP_LOG=1 MCE_FINDER_CUT_PROBE=1 ./target/debug/macEverything-app
```

（日志路径与 `MCE_APP_LOG` 的既有口径见 `main.rs::init_logger`；若未接，直接看终端 stderr。）

- [ ] **Step 2: 逐项实机验证并记录**

在 Finder 里对 `/tmp/mce-cut` 下的测试文件逐项操作，记录「成立 / 不成立 + 关键日志行」：

1. tap 能创建；访达前台时吞 ⌘X 并合成 ⌘C，剪贴板出现文件 URL（`pbpaste -Prefer public.file-url` 或 `osascript -e 'the clipboard as «class furl»'` 验证）。
2. ⌘V 被改写为 ⌥⌘V，Finder 执行移动；跨磁盘（外接卷）退化为拷贝；重名弹 Replace/Keep Both。
3. 焦点 role 矩阵：图标/列表/分栏视图（有/无选中）、桌面、重命名框（图标与列表内联）、搜索框、「前往文件夹」、显示简介注释框、废纸篓——文本族必须落在 Text。
4. 同步 AX 查询耗时分布；Finder 大文件复制期间 `.cannotComplete` 的频率。
5. 键位翻译：ABC、拼音输入法、Dvorak 三种布局下，`kind=Cut` 的键与 Finder 实际响应的键一致（日志里 `kind=` 只对 x/v/Esc 出现）。
6. `changeCount` 在 tap 线程读取无异常（连续 100 次 ⌘V 判定不崩、不返回脏值）。
7. 全窗隐藏空闲 10 分钟后 ⌘X 仍即时生效（App Nap 抑制在起作用）；可临时注释 `begin_activity` 对照复现「tap 被禁用」。
8. tap 被禁用（可在系统设置撤销授权再恢复，或长时间挂起模拟）后 `tapDisabledBy*` → 重开生效。
9. 多选 1000 个文件时剪贴板落地延迟（arming 日志的代数变化时刻），确认 2s/0.5s 取值够用。
10. 前台切换 enable/disable 边界：从别的 App 切到 Finder 后第一下 ⌘X 不漏。
11. 授权生效：运行中的 dev 进程获授权后 `start()` 能否直接建 tap；不能则记录需要重试/重启。
12. 剪贴板 2 秒无变化时不 arm；随便 ⌘C 一段文字后 ⌘V 仍是普通粘贴。

- [ ] **Step 3: 写结论文档**

按面板助手的先例（`2026-11-04-save-panel-assist-probe-findings.md`）写：
`docs/superpowers/specs/2026-12-13-finder-cut-probe-findings.md`，逐项列「结论 / 证据（日志行）/ 对设计的修订」。设计若有修订，直接改 `2026-12-13-finder-cut-design.md` 并在此文引用。

- [ ] **Step 4: 提交**

```bash
git add docs/superpowers/specs/
git -c user.name=modouai -c user.email=zhaoyh603@163.com commit -m "docs(app): ⌘X 剪切 M0 探针实机结论" -m "Co-Authored-By: Claude Opus 5 <noreply@anthropic.com>"
```

---

### Task 8: HUD

**Files:**
- Modify: `crates/app/Cargo.toml`（objc2-app-kit features 加 `"NSTextField"`）
- Modify: `crates/app/src/platform/finder_cut_mac.rs`（HUD 模块段）
- Test: 纯逻辑（`hud_schedule` / `hud_origin`）已在 Task 3 覆盖

- [ ] **Step 1: 加依赖 feature**

`crates/app/Cargo.toml` 的 `objc2-app-kit` features 列表里、`"NSAlert"` 一带之后加：

```toml
    # 访达 ⌘X 剪切 HUD:原生文本标签(NSTextField::labelWithString)。
    "NSTextField",
```

- [ ] **Step 2: 写 HUD 代码**

`finder_cut_mac.rs` 顶部 import 换成最终形态（补 HUD 与坐标类型）：

```rust
use std::cell::RefCell;
use std::collections::HashSet;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicPtr, AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use objc2::rc::Retained;
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, AnyThread, ClassType, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSBackingStoreType, NSColor, NSEvent, NSFloatingWindowLevel, NSPasteboard, NSScreen,
    NSTextField, NSView, NSVisualEffectBlendingMode, NSVisualEffectMaterial, NSVisualEffectState,
    NSVisualEffectView, NSWindow, NSWindowCollectionBehavior, NSWindowStyleMask, NSWorkspace,
    NSWorkspaceDidActivateApplicationNotification,
};
use objc2_foundation::{
    NSActivityOptions, NSArray, NSNotification, NSObject, NSProcessInfo, NSString, NSURL, NSPoint,
    NSRect, NSSize,
};

use super::ax_ffi::{self, attr};
use super::cg_events;
use super::finder_cut::{
    self, classify_key, CutPhase, FocusKind, KeyKind, Mods, PhaseTag, TapDecision, TickEvent,
    Tracker,
};
```

thread_local 区追加：

```rust
thread_local! {
    /// HUD 窗口(主线程;淡出结束后释放)。
    static HUD: RefCell<Option<Hud>> = const { RefCell::new(None) };
    /// HUD 代际(显示中再次剪切时作废旧淡出链)。
    static HUD_SEQ: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}
```

结构体与函数：

```rust
struct Hud {
    window: Retained<NSWindow>,
    label: Retained<NSTextField>,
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
    HUD.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.is_none() {
            *slot = build_hud(mtm);
        }
        let Some(hud) = slot.as_ref() else {
            return;
        };
        hud.label.setStringValue(&NSString::from_str(&text));
        hud.label.sizeToFit();
        let padding = NSSize::new(22.0, 14.0);
        let size = NSSize::new(
            hud.label.frame().size.width + padding.width * 2.0,
            hud.label.frame().size.height + padding.height * 2.0,
        );
        hud.window.setContentSize(size);
        if let Some(content) = hud.window.contentView() {
            content.setFrame(NSRect::new(NSPoint::new(0.0, 0.0), size));
        }
        hud.label
            .setFrameOrigin(NSPoint::new(padding.width, padding.height));
        let (x, y) = finder_cut::hud_origin(screen_visible_frame(mtm), (size.width, size.height));
        hud.window.setFrameOrigin(NSPoint::new(x, y));
        hud.window.setAlphaValue(0.0);
        hud.window.orderFrontRegardless();
    });
    for (delay_ms, alpha) in finder_cut::hud_schedule() {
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
                    hud.window.setAlphaValue(alpha as f64);
                    if alpha == 0.0 {
                        hud.window.orderOut(None);
                    }
                }
            });
            if alpha == 0.0 {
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

fn build_hud(mtm: MainThreadMarker) -> Option<Hud> {
    let label = NSTextField::labelWithString(&NSString::from_str(""), mtm);
    label.sizeToFit();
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
        NSWindowCollectionBehavior::CanJoinAllSpaces | NSWindowCollectionBehavior::Transient,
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
    let vib_view: &NSView = &vib;
    vib_view.addSubview(&label);
    window.setContentView(Some(vib_view));
    Some(Hud { window, label })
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
        .unwrap_or(NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1920.0, 1080.0)));
    (
        visible.origin.x,
        visible.origin.y,
        visible.size.width,
        visible.size.height,
    )
}
```

接线三处：
- `tick` 的 `Some(TickEvent::Armed { count })` 分支改成：`log::info!(...); hud_show_cut(count);`
- `cancel_if_current` 清空成功后调用 `hud_show_cancelled();`
- `stop()` 里调用 `hud_hide();`

- [ ] **Step 3: 编译与三门禁**

Run: `cargo test -p macEverything-app platform::finder_cut && cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings`
Expected: PASS。若 `NSTextField::labelWithString` 找不到：确认 Cargo.toml 的 `"NSTextField"` feature 已加、`cargo clean -p macEverything-app` 后重编。

- [ ] **Step 4: 实机观感**

`MCE_FINDER_CUT_PROBE=1` 跑 dev 构建，在 Finder 剪切一次：HUD 出现在鼠标所在屏顶部（距顶 110），不抢键盘焦点，约 1.6 秒后消失；Esc 取消时显示「已取消剪切」。

- [ ] **Step 5: 提交**

```bash
git add crates/app/Cargo.toml crates/app/src/platform/finder_cut_mac.rs
git -c user.name=modouai -c user.email=zhaoyh603@163.com commit -m "feat(app): 剪切 HUD(原生面板/淡入淡出/多屏定位)" -m "Co-Authored-By: Claude Opus 5 <noreply@anthropic.com>"
```

---

### Task 9: 设置视图（实验页第二行 + 确认模态泛化）

**Files:**
- Modify: `crates/app/src/ui/settings_view.rs:50-95`（`SettingsData`）
- Modify: `crates/app/src/ui/settings_view.rs:139-207`（`SettingsAction`）
- Modify: `crates/app/src/ui/settings_view.rs:409-439`（`RowKind`）
- Modify: `crates/app/src/ui/settings_view.rs:815-848`（实验页）
- Modify: `crates/app/src/ui/settings_view.rs:278-362`（模态泛化）
- Modify: `crates/app/src/ui/settings_view.rs:1630-1640`（`draw_row_body` 分派）
- Test: `crates/app/src/ui/settings_view.rs`（tests 模块）

- [ ] **Step 1: 写失败的测试**

tests 模块里替换 `experimental_page_has_panel_assist_row_only` 为：

```rust
    /// 实验页两行:目录助手 + ⌘X 剪切;不得串入其它页。
    /// 突变「第二行 kind 漏接」→ 第二条断言必红。
    #[test]
    fn experimental_page_has_both_rows() {
        let mut data = layout_test_data();
        data.active_tab = SettingsTab::Experimental;
        let out = run_body(&data);
        let texts = all_texts(&out);
        let labels: Vec<&str> = texts.iter().map(|text| text.galley.text()).collect();
        assert!(labels.contains(&i18n::s().row_panel_assist));
        assert!(labels.contains(&i18n::s().row_finder_cut));
        assert!(!labels.contains(&i18n::s().row_excluded));
    }
```

`settings_layout_has_all_rows` 里 `SettingsTab::Experimental` 的期望改为：

```rust
                SettingsTab::Experimental => &[
                    i18n::s().row_panel_assist,
                    i18n::s().row_finder_cut,
                ],
```

追加：

```rust
    /// ⌘X 剪切行:未授权且开关开时行尾出现授权链接;关态不出现。
    /// 突变「auth_link 条件反过来」→ 第二条断言必红。
    #[test]
    fn finder_cut_row_shows_auth_link_when_untrusted() {
        let mut data = with_tab(layout_test_data(), SettingsTab::Experimental);
        data.finder_cut = true;
        data.panel_assist = false; // 隔离:链接只能由 ⌘X 剪切行产生
        data.panel_assist_trusted = false;
        let labels: Vec<String> = all_texts(&run_body(&data))
            .iter()
            .map(|t| t.galley.text().to_owned())
            .collect();
        assert!(labels.iter().any(|l| l == i18n::s().panel_assist_unauthorized));

        data.finder_cut = false;
        let labels: Vec<String> = all_texts(&run_body(&data))
            .iter()
            .map(|t| t.galley.text().to_owned())
            .collect();
        assert!(!labels.iter().any(|l| l == i18n::s().panel_assist_unauthorized));
    }

    /// ⌘X 剪切确认模态:渲染标题/取消/启用。
    /// 突变把 finder_cut_enable_prompt 分支删掉 → 断言必红。
    #[test]
    fn finder_cut_enable_prompt_modal_renders() {
        let data = SettingsData {
            finder_cut_enable_prompt: true,
            ..with_tab(layout_test_data(), SettingsTab::Experimental)
        };
        let ctx = egui::Context::default();
        ctx.set_visuals(egui::Visuals::dark());
        let _ = run_frame(&ctx, &data, Vec::new());
        let out = run_frame(&ctx, &data, Vec::new()).0;
        let texts = all_texts(&out);
        let strings = i18n::s();
        find_text(&texts, strings.finder_cut_enable_title);
        find_text(&texts, strings.panel_assist_enable_confirm);
        find_text(&texts, strings.cancel);
    }
```

（确认按钮复用既有的「启用」文案 `panel_assist_enable_confirm`；取消按钮复用通用「取消」`cancel`——与实现里的 `finder_cut_modal_spec` 一致。）

`layout_test_data()` 的 `SettingsData` 字面量补三个字段：

```rust
            finder_cut: true,
            finder_cut_error: None,
            finder_cut_enable_prompt: false,
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p macEverything-app experimental_page_has_both_rows`
Expected: 编译失败（`SettingsData` 无 `finder_cut` 字段）。

- [ ] **Step 3: 加数据字段与动作**

`SettingsData` 的 `panel_assist_enable_prompt` 之后加：

```rust
    /// 访达 ⌘X 剪切开关（实验功能，settings.toml；默认关闭）。
    pub(crate) finder_cut: bool,
    /// ⌘X 剪切开关保存失败的内联错误。
    pub(crate) finder_cut_error: Option<SettingsError>,
    /// 未授权时开启 ⌘X 剪切 → 设置窗内确认模态。
    pub(crate) finder_cut_enable_prompt: bool,
```

`SettingsAction` 的 `ConfirmPanelAssistEnable` 之后加：

```rust
    /// 切换「访达 ⌘X 剪切」:关→开先弹确认模态(确认后才落盘)。
    SetFinderCut(bool),
    /// 「当前未授权，点击授权。」(⌘X 剪切行):注册并打开辅助功能设置页。
    OpenFinderCutAuth,
    /// ⌘X 剪切确认模态「取消」。
    DismissFinderCutEnable,
    /// ⌘X 剪切确认模态「启用」。
    ConfirmFinderCutEnable,
```

`RowKind` 的 `PanelAssist` 之后加：

```rust
    /// 访达 ⌘X 剪切行(开关 + 常驻说明;未授权时行尾带授权链接)。
    FinderCut,
```

- [ ] **Step 4: 实验页与行绘制**

`draw_experimental_page` 与 `draw_panel_assist_page` 替换为：

```rust
fn draw_experimental_page(
    ui: &mut egui::Ui,
    full_w: f32,
    data: &SettingsData,
    palette: &SettingsPalette,
    extra_h: f32,
    actions: &mut Vec<SettingsAction>,
) {
    let panel_error = data.panel_assist_error.as_ref().map(SettingsError::text);
    let cut_error = data.finder_cut_error.as_ref().map(SettingsError::text);
    let rows = [
        GroupRow {
            kind: RowKind::PanelAssist,
            spec: RowSpec::new(ROW_H).with_extra(extra_for(panel_error.is_some(), extra_h) + extra_h),
            error: panel_error.as_deref(),
            note: Some(i18n::s().row_panel_assist_desc),
            note2: None,
            hint: None,
        },
        GroupRow {
            kind: RowKind::FinderCut,
            spec: RowSpec::new(ROW_H).with_extra(extra_for(cut_error.is_some(), extra_h) + extra_h),
            error: cut_error.as_deref(),
            note: Some(i18n::s().row_finder_cut_desc),
            note2: None,
            hint: None,
        },
    ];
    draw_card(ui, full_w, None, &rows, data, palette, actions);
}
```

`draw_row_body` 的 match 里、`RowKind::PanelAssist => ...` 之后加：

```rust
        RowKind::FinderCut => draw_finder_cut_row(ui, body, data, palette, actions),
```

`draw_panel_assist_row` 之后加（结构镜像它）：

```rust
/// ⌘X 剪切行：左标签 + 右簇「[授权链接] [开关]」。
fn draw_finder_cut_row(
    ui: &mut egui::Ui,
    body: egui::Rect,
    data: &SettingsData,
    palette: &SettingsPalette,
    actions: &mut Vec<SettingsAction>,
) {
    let switch_size = egui::vec2(SWITCH_SIZE.0, SWITCH_SIZE.1);
    // 授权态两项功能共用(同一辅助功能权限),沿用目录助手的观测字段。
    let trusted = data.panel_assist_trusted;
    let auth_link = (data.finder_cut && !trusted).then_some(i18n::s().panel_assist_unauthorized);
    let link_w = auth_link
        .map(|label| text_width(ui, label, ADD_BUTTON_FONT))
        .unwrap_or(0.0);
    let mut cluster_w = switch_size.x;
    if auth_link.is_some() {
        cluster_w += LABEL_CONTROL_GAP + link_w;
    }
    let control = draw_row_label(
        ui,
        body,
        i18n::s().row_finder_cut,
        egui::vec2(cluster_w, switch_size.y),
        palette,
    );
    let switch = egui::Rect::from_min_size(
        egui::pos2(
            control.right() - switch_size.x,
            control.center().y - switch_size.y / 2.0,
        ),
        switch_size,
    );
    let link_rect = auth_link.map(|_| {
        egui::Rect::from_min_size(
            egui::pos2(
                switch.left() - LABEL_CONTROL_GAP - link_w,
                control.center().y - ADD_BUTTON_H / 2.0,
            ),
            egui::vec2(link_w, ADD_BUTTON_H),
        )
    });
    if let (Some(label), Some(rect)) = (auth_link, link_rect) {
        if draw_reset_text_button(
            ui,
            rect,
            "settings-finder-cut-auth",
            label,
            palette.text_secondary,
            palette.text_primary,
            true,
            palette,
        ) {
            actions.push(SettingsAction::OpenFinderCutAuth);
        }
    }
    if draw_switch(ui, switch, data.finder_cut, "settings-finder-cut", palette) {
        actions.push(SettingsAction::SetFinderCut(!data.finder_cut));
    }
}
```

- [ ] **Step 5: 模态泛化**

`draw_panel_assist_enable_modal` 整体替换为通用版本 + 两个 spec：

```rust
struct EnableModalSpec {
    id: &'static str,
    title: &'static str,
    message: &'static str,
    cancel: &'static str,
    confirm: &'static str,
    dismiss: SettingsAction,
    confirm_action: SettingsAction,
}

fn panel_assist_modal_spec() -> EnableModalSpec {
    EnableModalSpec {
        id: "panel-assist-enable-prompt",
        title: i18n::s().panel_assist_enable_title,
        message: i18n::s().panel_assist_enable_message,
        cancel: i18n::s().panel_assist_enable_cancel,
        confirm: i18n::s().panel_assist_enable_confirm,
        dismiss: SettingsAction::DismissPanelAssistEnable,
        confirm_action: SettingsAction::ConfirmPanelAssistEnable,
    }
}

fn finder_cut_modal_spec() -> EnableModalSpec {
    EnableModalSpec {
        id: "finder-cut-enable-prompt",
        title: i18n::s().finder_cut_enable_title,
        message: i18n::s().finder_cut_enable_message,
        cancel: i18n::s().cancel,
        confirm: i18n::s().panel_assist_enable_confirm,
        dismiss: SettingsAction::DismissFinderCutEnable,
        confirm_action: SettingsAction::ConfirmFinderCutEnable,
    }
}

/// 实验功能开启确认模态(「取消」/「启用」)。首按钮「取消」,回车不误开启。
fn draw_enable_modal(
    ui: &egui::Ui,
    palette: &SettingsPalette,
    spec: &EnableModalSpec,
    actions: &mut Vec<SettingsAction>,
) {
    let mut dismiss = false;
    let mut enable = false;
    let frame = egui::Frame::popup(ui.style())
        .fill(palette.window_fill)
        .stroke(egui::Stroke::new(1.0, palette.window_stroke))
        .inner_margin(egui::Margin::same(20))
        .corner_radius(egui::CornerRadius::same(CARD_RADIUS));
    let _ = egui::Modal::new(egui::Id::new(spec.id))
        .frame(frame)
        .backdrop_color(egui::Color32::from_black_alpha(80))
        .show(ui.ctx(), |ui| {
            ui.set_max_width(380.0);
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.label(
                egui::RichText::new(spec.title)
                    .font(ui_font::id(15.0))
                    .color(palette.text_primary),
            );
            ui.add_space(2.0);
            ui.add(
                egui::Label::new(
                    egui::RichText::new(spec.message)
                        .font(ui_font::id(12.0))
                        .color(palette.text_secondary),
                )
                .wrap(),
            );
            ui.add_space(14.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let enable_button = egui::Button::new(
                    egui::RichText::new(spec.confirm)
                        .font(ui_font::id(13.0))
                        .color(egui::Color32::WHITE),
                )
                .fill(palette.switch_on)
                .stroke(egui::Stroke::NONE)
                .corner_radius(egui::CornerRadius::same(SEG_RADIUS))
                .min_size(egui::vec2(84.0, 30.0));
                if ui.add(enable_button).clicked() {
                    enable = true;
                }
                ui.add_space(8.0);
                let cancel_button = egui::Button::new(
                    egui::RichText::new(spec.cancel)
                        .font(ui_font::id(13.0))
                        .color(palette.control_text),
                )
                .fill(palette.control_fill)
                .stroke(egui::Stroke::NONE)
                .corner_radius(egui::CornerRadius::same(SEG_RADIUS))
                .min_size(egui::vec2(84.0, 30.0));
                if ui.add(cancel_button).clicked() {
                    dismiss = true;
                }
            });
        });
    if dismiss {
        actions.push(spec.dismiss.clone());
    }
    if enable {
        actions.push(spec.confirm_action.clone());
    }
}
```

`draw_body` 里原来的模态分支替换为：

```rust
    if data.panel_assist_enable_prompt {
        draw_enable_modal(ui, &palette, &panel_assist_modal_spec(), &mut actions);
    }
    if data.finder_cut_enable_prompt {
        draw_enable_modal(ui, &palette, &finder_cut_modal_spec(), &mut actions);
    }
```

- [ ] **Step 6: 运行测试 + 突变验证**

Run: `cargo test -p macEverything-app ui::settings_view`
Expected: PASS（既有 `panel_assist_enable_prompt_modal_renders` 也须绿）。

突变：把 `RowKind::FinderCut` 分支删掉 → `experimental_page_has_both_rows` 红；把 `auth_link` 条件改成 `!data.finder_cut` → `finder_cut_row_shows_auth_link_when_untrusted` 红。

- [ ] **Step 7: 提交**

```bash
cargo fmt && cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
git add crates/app/src/ui/settings_view.rs
git -c user.name=modouai -c user.email=zhaoyh603@163.com commit -m "feat(app): 设置实验页增加 ⌘X 剪切行与确认模态" -m "Co-Authored-By: Claude Opus 5 <noreply@anthropic.com>"
```

---

### Task 10: 设置动作接线与运行期启停

**Files:**
- Modify: `crates/app/src/ui/settings.rs`（`SettingsState` / `SettingsData::from_state` / `apply_action` / `apply_finder_cut`）
- Modify: `crates/app/src/ui/mod.rs`（`Shared` / `App::new` / `logic` / `refresh_panel_assist_trust_shared`）
- Test: `crates/app/src/ui/settings.rs`（tests）

- [ ] **Step 1: 写失败的测试**

`crates/app/src/ui/settings.rs` tests 模块（`panel_assist_result_updates_file_and_error` 之后）追加：

```rust
    /// ⌘X 剪切开关落地（纯状态）：保存失败也保留用户选择，仅显示内联错误。
    /// 突变「不清 finder_cut_error」→ 第二条断言必红。
    #[test]
    fn finder_cut_result_updates_file_and_error() {
        let mut state = test_state();
        assert!(!state.file.finder_cut);
        state.set_finder_cut_result(true, Some(SettingsError::SaveFailed));
        assert!(state.file.finder_cut);
        assert_eq!(state.finder_cut_error, Some(SettingsError::SaveFailed));
        state.set_finder_cut_result(true, None);
        assert_eq!(state.finder_cut_error, None, "保存成功须清错误");
    }

    /// 确认门:仅「关→开」弹确认;开→开、任何关闭不弹。
    /// 突变「去掉 !current」→ 第三条断言必红。
    #[test]
    fn finder_cut_confirm_only_on_off_to_on() {
        assert!(finder_cut_requires_confirm(false, true));
        assert!(!finder_cut_requires_confirm(false, false));
        assert!(!finder_cut_requires_confirm(true, true));
        assert!(!finder_cut_requires_confirm(true, false));
    }
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p macEverything-app finder_cut_result_updates_file_and_error`
Expected: 编译失败。

- [ ] **Step 3: 状态与动作落地（settings.rs）**

`SettingsState` 的 `panel_assist_enable_prompt` 之后加：

```rust
    /// ⌘X 剪切开关保存失败的内联错误。
    pub(crate) finder_cut_error: Option<SettingsError>,
    /// 用户点开关开启 → 确认模态（应用内；不先落盘）。
    pub(crate) finder_cut_enable_prompt: bool,
```

`SettingsState::new`（或 `test_state` 对应的构造）里对应字段初始化为 `None` / `false`。`set_panel_assist_result` 之后加：

```rust
    /// ⌘X 剪切开关落地（纯状态）：保存失败也保留用户选择，仅显示内联错误。
    pub(crate) fn set_finder_cut_result(&mut self, enabled: bool, error: Option<SettingsError>) {
        self.file.finder_cut = enabled;
        self.finder_cut_error = error;
    }
```

`clear_save_errors` 里补 `self.finder_cut_error = None;`。

`SettingsData::from_state` 里、`panel_assist_enable_prompt` 之后加：

```rust
            finder_cut: state.file.finder_cut,
            finder_cut_error: state.finder_cut_error.clone(),
            finder_cut_enable_prompt: state.finder_cut_enable_prompt,
```

`apply_action` 的 `SettingsAction::OpenPanelAssistAuth` 分支之后加：

```rust
        SettingsAction::SetFinderCut(enabled) => {
            let current = lock_shared(shared).settings.file.finder_cut;
            if finder_cut_requires_confirm(current, enabled) {
                lock_shared(shared).settings.finder_cut_enable_prompt = true;
                ctx.request_repaint_of(viewport_id());
            } else if !enabled {
                apply_finder_cut(shared, ctx, false);
            }
        }
        SettingsAction::DismissFinderCutEnable => {
            lock_shared(shared).settings.finder_cut_enable_prompt = false;
            ctx.request_repaint_of(viewport_id());
        }
        SettingsAction::ConfirmFinderCutEnable => {
            lock_shared(shared).settings.finder_cut_enable_prompt = false;
            apply_finder_cut(shared, ctx, true);
        }
        SettingsAction::OpenFinderCutAuth => {
            lock_shared(shared).settings.finder_cut_enable_prompt = false;
            log::info!("设置页:⌘X 剪切点击授权,注册并打开设置");
            platform::open_accessibility_settings();
            let save = { lock_shared(shared).settings.file.finder_cut };
            if save && !platform::panel_assist_trusted() {
                crate::ui::spawn_panel_trust_watcher(ctx);
            }
        }
```

`panel_assist_requires_confirm` 之后加：

```rust
/// ⌘X 剪切开关是否需要先弹确认:仅「关→开」。
fn finder_cut_requires_confirm(current: bool, requested: bool) -> bool {
    requested && !current
}

/// ⌘X 剪切开关:立即落共享态并写盘;失败仅内联留痕,不回退开关。
/// 运行期启用经 `finder_cut_sync_pending` 交给 `logic` 启停运行时。
fn apply_finder_cut(shared: &Arc<Mutex<Shared>>, ctx: &egui::Context, enabled: bool) {
    let trusted = crate::platform::panel_assist_trusted();
    let (mut file, data_dir) = {
        let s = lock_shared(shared);
        (s.settings.file.clone(), s.settings.data_dir.clone())
    };
    file.finder_cut = enabled;
    let error = store::save(&data_dir, &file).err().map(|err| {
        log::warn!("保存访达 ⌘X 剪切 {enabled} 已应用,但设置保存失败: {err:#}");
        SettingsError::SaveFailed
    });
    {
        let mut s = lock_shared(shared);
        let saved = error.is_none();
        s.panel_assist_trusted = trusted;
        s.finder_cut_enabled = enabled && trusted;
        s.finder_cut_sync_pending = true;
        s.settings.set_finder_cut_result(enabled, error);
        if saved {
            s.settings.clear_save_errors();
        }
    }
    log::info!("访达 ⌘X 剪切 → {enabled}(已授权 {trusted})");
    if enabled && !trusted {
        platform::open_accessibility_settings();
        crate::ui::spawn_panel_trust_watcher(ctx);
    }
    ctx.request_repaint_of(viewport_id());
    ctx.request_repaint_of(egui::ViewportId::ROOT);
}
```

- [ ] **Step 4: Shared 与 logic（ui/mod.rs）**

`Shared` 的 `panel_detector_start_pending` 之后加：

```rust
    /// ⌘X 剪切生效开关(设置开启 ∧ 已授权);运行期由 `logic` 启停。
    pub finder_cut_enabled: bool,
    /// 运行期启停请求(开关/授权跃迁置位;`logic` 消费一次)。
    pub finder_cut_sync_pending: bool,
```

`App::new` 的 `Shared { ... }` 字面量补：

```rust
            finder_cut_enabled,
            finder_cut_sync_pending: false,
```

并在 `Shared` 构造**之前**（`panel_assist_enabled` 计算附近，`settings_file` 尚未被移动时）加：

```rust
        let finder_cut_enabled = settings_file.finder_cut && panel_assist_trusted;
```

`App::new` 里、`let detector_rx = ...;` 之后加（启动即生效时直接起运行时）：

```rust
        // ⌘X 剪切:开关开且已授权 → 启动运行时(tap + 前台观察者)。
        // 关闭/未授权时 `logic` 的 pending 分支会兜底停止。
        if finder_cut_enabled {
            if platform::finder_cut_start() {
                log::info!("访达 ⌘X 剪切运行时已启动");
            } else {
                log::warn!("访达 ⌘X 剪切运行期启动失败(授权未生效?)");
            }
        }
```

`logic` 里、保存面板 detector 的 pending 消费之后加：

```rust
        // ⌘X 剪切:运行期开关/授权跃迁 → 启停运行时(幂等;stop 只禁 tap)。
        let finder_cut_sync = {
            let mut s = self.shared();
            let pending = std::mem::take(&mut s.finder_cut_sync_pending);
            (pending, s.finder_cut_enabled)
        };
        if finder_cut_sync.0 {
            if finder_cut_sync.1 {
                if platform::finder_cut_start() {
                    log::info!("访达 ⌘X 剪切运行时已启动(运行期)");
                } else {
                    log::warn!("访达 ⌘X 剪切运行期启动失败(授权未生效?)");
                }
            } else {
                platform::finder_cut_stop();
            }
        }
```

`refresh_panel_assist_trust_shared` 里追加 ⌘X 剪切的重算（授权跃迁时两项一起收敛）：

```rust
    let cut_save = {
        let s = lock_shared(shared);
        s.settings.file.finder_cut
    };
    {
        let mut s = lock_shared(shared);
        let cut_enabled = cut_save && trusted;
        if s.finder_cut_enabled != cut_enabled {
            s.finder_cut_enabled = cut_enabled;
            s.finder_cut_sync_pending = true;
        }
    }
```

（放在既有 `s.panel_assist_trusted = trusted;` 之后、`log::info!` 之前；注意该函数在 `trusted == last_trusted` 时早退——早退条件不影响首次构造：`App::new` 已按设置与授权直接启动。）

- [ ] **Step 5: 运行测试 + 三门禁**

Run: `cargo test -p macEverything-app ui::settings && cargo test --workspace`
Expected: PASS（含既有面板助手用例）。

- [ ] **Step 6: 突变验证 + 提交**

突变：`apply_finder_cut` 不置 `finder_cut_sync_pending` → 运行期开关不生效（人工观察「关→开不启用」，还原）。

```bash
cargo fmt && cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
git add crates/app/src/ui/settings.rs crates/app/src/ui/mod.rs
git -c user.name=modouai -c user.email=zhaoyh603@163.com commit -m "feat(app): ⌘X 剪切设置动作与运行期启停接线" -m "Co-Authored-By: Claude Opus 5 <noreply@anthropic.com>"
```

---

### Task 11: 托盘待授权项（组合文案）

**Files:**
- Modify: `crates/app/src/tray.rs:60-70`（`ids`）、`85-105`（`TrayMsg`）、`143-158`（`dispatch`）、`176-230`（`TrayRuntime`/`relabel`）、`329-365`（安装条件）
- Modify: `crates/app/src/ui/mod.rs:1511-1522`（`TrayMsg::PanelAssistAuth` 处理）
- Test: `crates/app/src/tray.rs`（tests）

- [ ] **Step 1: 写失败的测试**

`crates/app/src/tray.rs` tests 追加：

```rust
    /// 待授权项文案按组合取:仅目录助手/仅 ⌘X 剪切/两者都有。
    /// 突变「cut 分支恒返回 panel 文案」→ 第二条断言必红。
    #[test]
    fn auth_label_by_combination() {
        assert_eq!(auth_label(true, false), Some(i18n::s().tray_panel_assist_auth));
        assert_eq!(auth_label(false, true), Some(i18n::s().tray_finder_cut_auth));
        assert_eq!(auth_label(true, true), Some(i18n::s().tray_auth_both));
        assert_eq!(auth_label(false, false), None);
    }
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p macEverything-app auth_label_by_combination`
Expected: 编译失败。

- [ ] **Step 3: 实现**

`tray.rs` 的 `dispatch` 之后加：

```rust
/// 待授权项文案（两项功能共用同一辅助功能权限；无待办 = None）。
pub fn auth_label(panel_pending: bool, cut_pending: bool) -> Option<&'static str> {
    match (panel_pending, cut_pending) {
        (true, false) => Some(i18n::s().tray_panel_assist_auth),
        (false, true) => Some(i18n::s().tray_finder_cut_auth),
        (true, true) => Some(i18n::s().tray_auth_both),
        (false, false) => None,
    }
}
```

`TrayRuntime` 的 `panel_assist: Option<MenuItem>,` 之后加：

```rust
    /// 待授权项条件（install 时定案；语言切换时按当前语言重算文案）。
    auth_pending: (bool, bool),
```

安装块里把 `panel_assist_pending` 一段替换为：

```rust
    let settings_now = crate::settings::load(&paths.data_dir);
    let trusted_now = crate::platform::panel_assist_trusted();
    let panel_pending = settings_now.save_panel_assist && !trusted_now;
    let cut_pending = settings_now.finder_cut && !trusted_now;
    let pending_label = auth_label(panel_pending, cut_pending);
```

`panel_assist` 挂载分支替换为：

```rust
    let panel_assist = if let Some(label) = pending_label {
        let item = MenuItem::with_id(ids::PANEL_ASSIST, label, true, None);
        // index 6 = 「设置…」当前位置:插到它前面,仍在「自启+设置+更新」组内。
        if let Err(err) = menu.insert(&item, 6) {
            log::warn!("托盘待授权项挂载失败: {err}");
            None
        } else {
            log::info!("托盘待授权项挂载({label})");
            Some(item)
        }
    } else {
        None
    };
```

`TrayRuntime` 构造字面量补 `auth_pending: (panel_pending, cut_pending),`。

`relabel` 里把 `self.panel_assist` 的文案更新替换为：

```rust
        if let Some(item) = &self.panel_assist {
            if let Some(label) = auth_label(self.auth_pending.0, self.auth_pending.1) {
                item.set_text(label);
            }
        }
```

`ui/mod.rs` 的 `TrayMsg::PanelAssistAuth` 分支里，把

```rust
                    let save = self.shared().settings.file.save_panel_assist;
                    if save && !platform::panel_assist_trusted() {
                        spawn_panel_trust_watcher(ctx);
                    }
```

改为：

```rust
                    let (save_panel, save_cut) = {
                        let s = self.shared();
                        (s.settings.file.save_panel_assist, s.settings.file.finder_cut)
                    };
                    if (save_panel || save_cut) && !platform::panel_assist_trusted() {
                        spawn_panel_trust_watcher(ctx);
                    }
```

- [ ] **Step 4: 运行测试 + 突变验证**

Run: `cargo test -p macEverything-app tray`
Expected: PASS（含 `dispatch_maps_menu_ids`）。

突变：`auth_label` 的 `(false, true)` 分支返回 `tray_panel_assist_auth` → 测试红。

- [ ] **Step 5: 提交**

```bash
cargo fmt && cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
git add crates/app/src/tray.rs crates/app/src/ui/mod.rs
git -c user.name=modouai -c user.email=zhaoyh603@163.com commit -m "feat(app): 托盘待授权项覆盖两项功能" -m "Co-Authored-By: Claude Opus 5 <noreply@anthropic.com>"
```

---

### Task 12: 实机验收矩阵与文档同步

**Files:**
- Modify: `docs/architecture.md`（「v2.0 增补」之后）
- Modify: `README.md` / `README.zh-CN.md`（特性列表）
- Modify: `docs/superpowers/specs/2026-12-13-finder-cut-design.md`（如 Task 7 有修订）

- [ ] **Step 1: 实机验收（人工；`HOME` 隔离不适用，GUI 需真实环境）**

用 `/tmp/mce-cut/src|dst` 下的一次性测试文件执行并逐条记录：

- 视图：图标 / 列表 / 分栏 / 桌面 / 废纸篓；剪切→同窗移动、跨窗移动、跨卷（应拷贝）。
- 文本框：重命名（图标、列表内联）、搜索框、「前往文件夹」、显示简介注释——⌘X/⌘V/Esc 均原生。
- 流程：剪切后再 ⌘C（退化为拷贝）；连续两次 ⌘X；按住 ⌘X/⌘V 不重复动作；剪切后无选中再 ⌘X；Esc 取消后 ⌘V 无动作；剪切后 ⌘Z 撤销。
- 开关：运行期关→开即时生效（HUD 出现）；开→关后 ⌘X 恢复原生；未授权（`MCE_FORCE_UNTRUSTED=1`）不生效且行尾显示授权链接；授权后免重启生效；Finder 重启后照常。
- 资源：空闲 60s CPU 0%（`ps -o %cpu` 采样）；隐藏态常驻内存与改前对比不增（Activity Monitor 或 `footprint`）。

- [ ] **Step 2: 文档同步**

`docs/architecture.md` 在「保存面板目录助手(浮层 = 第四视口)」之后加：

```markdown
### 访达 ⌘X 剪切（实验）

- `finder_cut`：跨平台纯逻辑——相位状态机（Idle/Arming/Armed + 剪贴板代数）、
  逐键分类（`UCKeyTranslate` cmdKey 翻译、ANSI 回退）、HUD 时序与定位。
- `finder_cut_mac`：会话级事件 tap 只在访达前台启用；⌘X 吞掉并合成 ⌘C，
  主线程按剪贴板代数记「已剪切」；⌘V 吞掉并合成 ⌥⌘V，移动仍由 Finder 完成
  （⌘Z、冲突弹窗、鉴权均为原生）；Esc 取消并清空剪贴板（代数相符才清）。
  焦点判定在 tap 线程内同步查 AX（0.1s 上限，`.cannotComplete` 按文本放行）；
  生效期持 `userInitiatedAllowingIdleSystemSleep` 抑制 App Nap。HUD 为原生
  borderless NSWindow（HUDWindow 材质），不抢焦点、不常驻。
- 已知限制：图标不变淡（Finder 无接口）；只能键盘，Finder 菜单「粘贴」不受影响；
  父目录展开的子文件夹/标签父目录内粘贴失效（Finder 自身缺陷）。
```

`README.md` / `README.zh-CN.md` 的特性列表（Directory Assist 一条之后）加一条：

```markdown
- **Finder ⌘X Cut (experimental)**: ⌘X cuts files in Finder; ⌘V moves them. Esc cancels (off by default; needs the Device Control and Data Access permission)
```

中文：

```markdown
- **访达 ⌘X 剪切（实验）**：访达里 ⌘X 剪切文件，⌘V 移动；Esc 取消（默认关闭，需「设备控制和数据访问」权限）
```

- [ ] **Step 3: 提交**

```bash
git add docs/architecture.md README.md README.zh-CN.md docs/superpowers/specs/
git -c user.name=modouai -c user.email=zhaoyh603@163.com commit -m "docs: 访达 ⌘X 剪切实机验收与文档同步" -m "Co-Authored-By: Claude Opus 5 <noreply@anthropic.com>"
```

---

### Task 13: 三门禁、实机冒烟与收尾

- [ ] **Step 1: 全量门禁**

```bash
cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
```

Expected: 全绿。

- [ ] **Step 2: 冒烟（不碰真实数据）**

```bash
mkdir -p /tmp/mce-smoke/Documents && echo x > /tmp/mce-smoke/Documents/探针.md
HOME=/tmp/mce-smoke MCE_ROOTS=/tmp/mce-smoke timeout 20 ./target/release/macEverything start && sleep 2
HOME=/tmp/mce-smoke ./target/release/macEverything query "探针"
HOME=/tmp/mce-smoke ./target/release/macEverything stop
```

Expected: status 就绪、查询命中、stop 正常（确认本次改动没有波及 daemon/增量逻辑）。

- [ ] **Step 3: 分支收尾**

```bash
git status --short        # 期望干净
```

分支 `feat/finder-cut` 已包含设计与实现；随后按 `superpowers:finishing-a-development-branch` 决定合并 / PR。

---

## 设计条目与任务的对应

| 设计条目 | 任务 |
|---|---|
| 设置键 `finder_cut`（§5） | 1 |
| HUD/托盘/设置文案（§3.7/§5） | 2 |
| 相位状态机、按键分类、HUD 时序（§3.2–3.5/§3.7） | 3 |
| 事件 tap、AX 超时、合成键标记（§3.2/§3.4） | 4 |
| tap 线程、前台启停、键位翻译、焦点判定、App Nap（§3.2/§3.3/§3.5/§3.8） | 5 |
| 剪贴板轮询、⌘V 转换、Esc 取消清空（§3.4/§3.6） | 6 |
| M0 探针清单与结论（§7） | 7 |
| HUD（§3.7） | 8 |
| 设置行与确认模态（§5） | 9 |
| 设置动作、授权泛化、运行期启停（§3.8/§5） | 10 |
| 托盘待授权项（§5） | 11 |
| 实机矩阵、文档同步（§8/§10） | 12 |
| 三门禁与冒烟 | 13 |
