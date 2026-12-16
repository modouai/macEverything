//! 访达 ⌘X 剪切的跨平台纯逻辑：相位状态机、按键分类、HUD 时序与定位。
//!
//! 平台层（`finder_cut_mac`）只做 I/O——事件 tap、AX、剪贴板、窗口；全部决策
//! 在这里，单测可在任意平台跑（与 `panel_assist` 同款）。

// 以下纯逻辑项由后续任务（平台层 `finder_cut_mac` 与 UI 接线）消费；
// 本提交仅有单测调用，逐项 allow 放行 dead_code。
#[allow(dead_code)]
pub const COPY_TIMEOUT_MS: u64 = 2_000;
#[allow(dead_code)]
pub const SETTLE_MS: u64 = 500;
#[allow(dead_code)]
pub const KEY_X_ANSI: u16 = 0x07;
#[allow(dead_code)]
pub const KEY_C_ANSI: u16 = 0x08;
#[allow(dead_code)]
pub const KEY_V_ANSI: u16 = 0x09;
#[allow(dead_code)]
pub const KEY_L_ANSI: u16 = 0x25; // kVK_ANSI_L
#[allow(dead_code)]
pub const KEY_ESCAPE: u16 = 0x35;
#[allow(dead_code)]
pub const HUD_FADE_IN_MS: u64 = 150;
#[allow(dead_code)]
pub const HUD_HOLD_MS: u64 = 1_200;
#[allow(dead_code)]
pub const HUD_FADE_OUT_MS: u64 = 250;
#[allow(dead_code)]
pub const HUD_STEP_MS: u64 = 25;
#[allow(dead_code)]
pub const HUD_TOP_INSET: f64 = 110.0;

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyKind {
    Cut,
    Paste,
    Escape,
    Lock,
    Other,
}

/// 主线程预解析出的键码表（布局翻译一次算好；tap 线程只读原子，不调 TIS/UCKeyTranslate）。
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyMap {
    pub cut: u16,
    pub paste: u16,
    pub lock: u16,
}

#[allow(dead_code)]
impl Default for KeyMap {
    fn default() -> Self {
        Self {
            cut: KEY_X_ANSI,
            paste: KEY_V_ANSI,
            lock: KEY_L_ANSI,
        }
    }
}

/// 从「键码 → 按住 ⌘ 时输入的字符」翻译器解析键码表：命中 x/v/l 的键码各取首个；
/// 翻译器 None（布局不可用或个别键位无翻译）不参与判定，保留 ANSI 默认值。
#[allow(dead_code)]
pub fn keymap_from_translator<F: FnMut(u16) -> Option<char>>(mut translate: F) -> KeyMap {
    let mut map = KeyMap::default();
    let (mut found_cut, mut found_paste, mut found_lock) = (false, false, false);
    for code in 0u16..128 {
        let Some(ch) = translate(code) else {
            continue;
        };
        match classify_key(Some(ch), code) {
            KeyKind::Cut if !found_cut => {
                map.cut = code;
                found_cut = true;
            }
            KeyKind::Paste if !found_paste => {
                map.paste = code;
                found_paste = true;
            }
            KeyKind::Lock if !found_lock => {
                map.lock = code;
                found_lock = true;
            }
            _ => {}
        }
    }
    map
}

/// 键码 → 键种（tap 线程用；Esc 恒 0x35）。
#[allow(dead_code)]
pub fn classify_keycode(keymap: KeyMap, keycode: u16) -> KeyKind {
    if keycode == KEY_ESCAPE {
        KeyKind::Escape
    } else if keycode == keymap.cut {
        KeyKind::Cut
    } else if keycode == keymap.paste {
        KeyKind::Paste
    } else if keycode == keymap.lock {
        KeyKind::Lock
    } else {
        KeyKind::Other
    }
}

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Mods {
    pub command: bool,
    pub option: bool,
    pub shift: bool,
    pub control: bool,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusKind {
    Text,
    NonText,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhaseTag {
    Idle,
    Arming,
    Armed,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CutPhase {
    Idle,
    Arming {
        before: i64,
        started_ms: u64,
    },
    Armed {
        generation: i64,
        settle_until_ms: u64,
    },
}

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TapDecision {
    Pass,
    Cut,
    Move,
    Cancel,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TickEvent {
    Armed { count: usize },
    Expired,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tracker {
    pub phase: CutPhase,
    pub watching: bool,
}

#[allow(dead_code)]
pub fn classify_key(translated: Option<char>, keycode: u16) -> KeyKind {
    if keycode == KEY_ESCAPE {
        return KeyKind::Escape;
    }
    match translated {
        Some('x') => KeyKind::Cut,
        Some('v') => KeyKind::Paste,
        Some('l') => KeyKind::Lock,
        Some(_) => KeyKind::Other,
        None => match keycode {
            KEY_X_ANSI => KeyKind::Cut,
            KEY_V_ANSI => KeyKind::Paste,
            KEY_L_ANSI => KeyKind::Lock,
            _ => KeyKind::Other,
        },
    }
}

#[allow(dead_code)]
pub fn role_is_text(role: Option<&str>, value_settable: bool) -> bool {
    let Some(role) = role else {
        return true; // 读不到按文本:宁可多放行,不可吃掉文字剪切
    };
    const TEXT_ROLES: [&str; 4] = ["AXTextField", "AXTextArea", "AXComboBox", "AXSearchField"];
    TEXT_ROLES.contains(&role) && value_settable
}

#[allow(dead_code)]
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

/// `hud_schedule` 中仅最后一步是终止步(orderOut + 释放 HUD);首步 (0, 0.0)
/// 是同步初值,不是终止步。
pub fn hud_is_terminal_step(index: usize, len: usize) -> bool {
    len > 0 && index + 1 == len
}

#[allow(dead_code)]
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

#[allow(dead_code)]
pub fn hud_origin(visible: (f64, f64, f64, f64), size: (f64, f64)) -> (f64, f64) {
    let (vx, vy, vw, vh) = visible;
    let (w, h) = size;
    let x = (vx + (vw - w) / 2.0).clamp(vx, (vx + vw - w).max(vx));
    let y = (vy + vh - HUD_TOP_INSET - h).clamp(vy, (vy + vh - h).max(vy));
    (x, y)
}

#[allow(dead_code)]
impl Mods {
    pub fn command_only(self) -> bool {
        self.command && !self.option && !self.shift && !self.control
    }
    pub fn bare(self) -> bool {
        !self.command && !self.option && !self.shift && !self.control
    }
}

#[allow(dead_code)]
const GEN_MASK: u64 = (1 << 56) - 1;

#[allow(dead_code)]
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

#[allow(dead_code)]
impl Tracker {
    pub fn idle() -> Self {
        Self {
            phase: CutPhase::Idle,
            watching: false,
        }
    }
    pub fn start(now_ms: u64, generation: i64) -> Self {
        Self {
            phase: CutPhase::Arming {
                before: generation,
                started_ms: now_ms,
            },
            watching: true,
        }
    }
    /// 一发剪贴板采样。返回 `Some(Armed)` 时调用方弹 HUD;`watching` 为 false
    /// 时不再排下一拍(之后的剪贴板变化在 ⌘V/Esc 时惰性核对)。
    pub fn tick(
        &mut self,
        now_ms: u64,
        generation: i64,
        file_url_count: usize,
    ) -> Option<TickEvent> {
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
                    Some(TickEvent::Armed {
                        count: file_url_count,
                    })
                } else if now_ms.saturating_sub(started_ms) >= COPY_TIMEOUT_MS {
                    self.phase = CutPhase::Idle;
                    self.watching = false;
                    Some(TickEvent::Expired)
                } else {
                    None
                }
            }
            CutPhase::Armed {
                generation: g,
                settle_until_ms,
            } => {
                if now_ms >= settle_until_ms {
                    self.watching = false;
                } else if generation != g {
                    self.phase = CutPhase::Armed {
                        generation,
                        settle_until_ms,
                    };
                }
                None
            }
        }
    }
}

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

    /// ⌘L 识别：布局翻译 'l' 优先，读不到布局回落 ANSI L(0x25)；其它键不受影响。
    /// 突变「去掉 Some('l') 分支」→ 第一条必红。
    #[test]
    fn classify_key_recognizes_lock() {
        assert_eq!(classify_key(Some('l'), KEY_L_ANSI), KeyKind::Lock);
        assert_eq!(
            classify_key(Some('l'), KEY_X_ANSI),
            KeyKind::Lock,
            "布局优先于物理键码"
        );
        assert_eq!(classify_key(None, KEY_L_ANSI), KeyKind::Lock);
        assert_eq!(classify_key(None, KEY_X_ANSI), KeyKind::Cut);
        assert_eq!(classify_key(Some('q'), KEY_L_ANSI), KeyKind::Other);
        assert_eq!(
            classify_key(Some('l'), KEY_ESCAPE),
            KeyKind::Escape,
            "Esc 优先"
        );
    }

    /// 主线程键码表解析：布局翻译命中 x/v/l；翻译器 None(全缺或个别)保留 ANSI 默认。
    /// 突变「忽略翻译结果(恒默认)」→ Dvorak 断言必红;「None 按 ANSI 回落」→ partial 必红。
    #[test]
    fn keymap_from_translator_layout_and_fallback() {
        // Dvorak 式:物理 7 打 q、11 打 x、9 打 v、13 打 l;其余键无翻译。
        let dvorak = keymap_from_translator(|code| match code {
            7 => Some('q'),
            11 => Some('x'),
            9 => Some('v'),
            13 => Some('l'),
            _ => None,
        });
        assert_eq!(
            dvorak,
            KeyMap {
                cut: 11,
                paste: 9,
                lock: 13
            }
        );
        // 部分翻译:只有 13 有翻译;None 不得按 ANSI 回落覆盖(否则 0x25 会盖掉 lock=13)。
        let partial = keymap_from_translator(|code| (code == 13).then_some('l'));
        assert_eq!(
            partial,
            KeyMap {
                cut: KEY_X_ANSI,
                paste: KEY_V_ANSI,
                lock: 13
            }
        );
        // 布局能力不可用:回落 ANSI 默认。
        assert_eq!(keymap_from_translator(|_| None), KeyMap::default());
        assert_eq!(
            KeyMap::default(),
            KeyMap {
                cut: KEY_X_ANSI,
                paste: KEY_V_ANSI,
                lock: KEY_L_ANSI
            }
        );
    }

    /// 键码表分类:Esc 恒 Escape(优先于 cut/paste/lock),命中表项归类,其余 Other。
    /// 突变「Esc 判断放最后」→ 首条必红。
    #[test]
    fn classify_keycode_table() {
        let map = KeyMap {
            cut: 11,
            paste: 12,
            lock: 13,
        };
        assert_eq!(classify_keycode(map, KEY_ESCAPE), KeyKind::Escape);
        assert_eq!(classify_keycode(map, 11), KeyKind::Cut);
        assert_eq!(classify_keycode(map, 12), KeyKind::Paste);
        assert_eq!(classify_keycode(map, 13), KeyKind::Lock);
        assert_eq!(classify_keycode(map, 7), KeyKind::Other);
        assert_eq!(classify_keycode(map, KEY_C_ANSI), KeyKind::Other);
        let esc_cut = KeyMap {
            cut: KEY_ESCAPE,
            paste: KEY_V_ANSI,
            lock: KEY_L_ANSI,
        };
        assert_eq!(classify_keycode(esc_cut, KEY_ESCAPE), KeyKind::Escape);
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
        let cmd = Mods {
            command: true,
            ..Mods::default()
        };
        let bare = Mods::default();
        let armed = CutPhase::Armed {
            generation: 7,
            settle_until_ms: 500,
        };
        let arming = CutPhase::Arming {
            before: 0,
            started_ms: 0,
        };
        let idle = CutPhase::Idle;

        for (phase, gen_ok) in [(idle, false), (arming, false), (armed, true)] {
            assert_eq!(
                decide_tap(phase, KeyKind::Cut, cmd, FocusKind::NonText, gen_ok),
                TapDecision::Cut,
                "⌘X 在非文本焦点恒为剪切(无论相位)"
            );
        }
        assert_eq!(
            decide_tap(armed, KeyKind::Paste, cmd, FocusKind::NonText, true),
            TapDecision::Move
        );
        assert_eq!(
            decide_tap(armed, KeyKind::Paste, cmd, FocusKind::NonText, false),
            TapDecision::Pass,
            "代数不符 = 退化为普通粘贴"
        );
        assert_eq!(
            decide_tap(arming, KeyKind::Paste, cmd, FocusKind::NonText, false),
            TapDecision::Pass,
            "未 armed 不转换"
        );
        assert_eq!(
            decide_tap(idle, KeyKind::Paste, cmd, FocusKind::NonText, false),
            TapDecision::Pass
        );
        assert_eq!(
            decide_tap(armed, KeyKind::Escape, bare, FocusKind::NonText, true),
            TapDecision::Cancel
        );
        assert_eq!(
            decide_tap(armed, KeyKind::Escape, cmd, FocusKind::NonText, true),
            TapDecision::Pass,
            "⌘Esc 不取消"
        );
        assert_eq!(
            decide_tap(armed, KeyKind::Escape, bare, FocusKind::NonText, false),
            TapDecision::Pass
        );
        assert_eq!(
            decide_tap(idle, KeyKind::Escape, bare, FocusKind::NonText, false),
            TapDecision::Pass
        );
        for kind in [KeyKind::Cut, KeyKind::Paste, KeyKind::Escape] {
            assert_eq!(
                decide_tap(armed, kind, cmd, FocusKind::Text, true),
                TapDecision::Pass,
                "文本焦点一律放行"
            );
        }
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
            assert_eq!(
                decide_tap(armed, KeyKind::Cut, mods, FocusKind::NonText, true),
                TapDecision::Pass,
                "带其它修饰键不命中"
            );
        }
        assert_eq!(
            decide_tap(armed, KeyKind::Other, cmd, FocusKind::NonText, true),
            TapDecision::Pass
        );
    }

    /// 相位原子字往返:tag 与代数字段稳定(代数占低 56 位;changeCount 实际远小于此)。
    /// 突变「pack 高位错位」→ 往返必红。
    #[test]
    fn phase_pack_roundtrip() {
        for phase in [
            CutPhase::Idle,
            CutPhase::Arming {
                before: 42,
                started_ms: 100,
            },
            CutPhase::Armed {
                generation: 424_242,
                settle_until_ms: 600,
            },
            CutPhase::Armed {
                generation: (1 << 56) - 1,
                settle_until_ms: 0,
            },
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
        assert_eq!(
            t.phase,
            CutPhase::Arming {
                before: 100,
                started_ms: 1_000
            }
        );
        assert_eq!(t.tick(1_500, 100, 0), None, "未变化");

        // 变化但没文件 URL(别的复制/数据未写入):继续等。
        assert_eq!(t.tick(1_600, 101, 0), None);
        assert_eq!(
            t.phase,
            CutPhase::Arming {
                before: 100,
                started_ms: 1_000
            }
        );

        // 变化且含 3 个文件 URL:armed,进入 settle。
        assert_eq!(t.tick(1_700, 102, 3), Some(TickEvent::Armed { count: 3 }));
        assert_eq!(
            t.phase,
            CutPhase::Armed {
                generation: 102,
                settle_until_ms: 2_200
            }
        );
        assert!(t.watching);

        // settle 窗内再次变化:更新代数,窗口不变。
        assert_eq!(t.tick(1_800, 103, 3), None);
        assert_eq!(
            t.phase,
            CutPhase::Armed {
                generation: 103,
                settle_until_ms: 2_200
            }
        );

        // settle 结束:停止观察(之后的失效留给 ⌘V/Esc 惰性判定)。
        assert_eq!(t.tick(2_200, 103, 3), None);
        assert!(!t.watching);
        assert_eq!(
            t.phase,
            CutPhase::Armed {
                generation: 103,
                settle_until_ms: 2_200
            }
        );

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
        assert!(
            plan[7..].windows(2).all(|w| w[1].1 <= w[0].1),
            "淡出阶段 alpha 不增"
        );
    }

    /// 仅最后一步是终止步;首步 (0, 0.0) 不得被当成终止步。
    /// 突变「index == 0」或「多步终止」→ 必红。
    #[test]
    fn hud_terminal_only_last_step() {
        let plan = hud_schedule();
        let len = plan.len();
        let terminals: Vec<usize> = (0..len).filter(|&i| hud_is_terminal_step(i, len)).collect();
        assert_eq!(terminals, vec![len - 1]);
        assert!(!hud_is_terminal_step(0, len));
        assert!(!hud_is_terminal_step(0, 0));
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
