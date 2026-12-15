//! 应用内更新界面 token（设计 §4.4；数值真源 = 原型）。
//!
//! 与 `tokens.rs` / `window_tokens.rs` / `settings_tokens.rs` 同一纪律：绘制层
//! 不写色值；深浅两套整表由 `palette(dark)` 取。

use eframe::egui;

/// `#RRGGBBAA` → `Color32`。
#[allow(dead_code)]
fn c(hex: u32) -> egui::Color32 {
    egui::Color32::from_rgba_unmultiplied(
        ((hex >> 24) & 0xFF) as u8,
        ((hex >> 16) & 0xFF) as u8,
        ((hex >> 8) & 0xFF) as u8,
        (hex & 0xFF) as u8,
    )
}

/// 更新提示条与更新窗口的全套颜色。
#[allow(dead_code)]
#[derive(Clone, Copy)]
pub struct UpdatePalette {
    pub banner_fill: egui::Color32,
    pub banner_icon: egui::Color32,
    pub accent: egui::Color32,
    #[allow(dead_code)]
    pub accent_hover: egui::Color32,
    pub on_accent: egui::Color32,
    pub tag_new_fill: egui::Color32,
    pub tag_new_text: egui::Color32,
    pub tag_improve_fill: egui::Color32,
    pub tag_improve_text: egui::Color32,
    pub tag_fix_fill: egui::Color32,
    pub tag_fix_text: egui::Color32,
    pub progress_track: egui::Color32,
    pub error_text: egui::Color32,
    pub warn_text: egui::Color32,
    pub warn_fill: egui::Color32,
    pub ghost_text: egui::Color32,
}

#[allow(dead_code)]
pub fn dark() -> UpdatePalette {
    UpdatePalette {
        banner_fill: c(0x7C8EFF29),
        banner_icon: c(0xA9B6FFFF),
        accent: c(0x5B6FD9FF),
        accent_hover: c(0x6C7FF2FF),
        on_accent: c(0xFFFFFFFF),
        tag_new_fill: c(0x7C8EFF29),
        tag_new_text: c(0xA9B6FFFF),
        tag_improve_fill: c(0x34C75929),
        tag_improve_text: c(0x7ED99AFF),
        tag_fix_fill: c(0xFFFFFF14),
        tag_fix_text: c(0xA2AAB4FF),
        progress_track: c(0xFFFFFF1A),
        error_text: c(0xF87171FF),
        warn_text: c(0xF0B357FF),
        warn_fill: c(0xF59E0B29),
        ghost_text: c(0x8B929AFF),
    }
}

#[allow(dead_code)]
pub fn light() -> UpdatePalette {
    UpdatePalette {
        banner_fill: c(0x4A5CC414),
        banner_icon: c(0x4A5CC4FF),
        accent: c(0x4A5CC4FF),
        accent_hover: c(0x3F50AFFF),
        on_accent: c(0xFFFFFFFF),
        tag_new_fill: c(0xEEF0FBFF),
        tag_new_text: c(0x4A5CC4FF),
        tag_improve_fill: c(0xE9F5ECFF),
        tag_improve_text: c(0x1D6B3AFF),
        tag_fix_fill: c(0xECECF0FF),
        tag_fix_text: c(0x5F6774FF),
        progress_track: c(0x00000014),
        error_text: c(0xB91C1CFF),
        warn_text: c(0xB45309FF),
        warn_fill: c(0xF59E0B1F),
        ghost_text: c(0x6B7280FF),
    }
}

#[allow(dead_code)]
pub fn palette(is_dark: bool) -> UpdatePalette {
    if is_dark {
        dark()
    } else {
        light()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 钉住：深浅两套与设计 §4.4 表逐项相等。
    #[test]
    fn update_palette_matches_spec_table() {
        let rows = [
            (
                dark().banner_fill,
                light().banner_fill,
                0x7C8EFF29,
                0x4A5CC414,
                "提示条底",
            ),
            (
                dark().banner_icon,
                light().banner_icon,
                0xA9B6FFFF,
                0x4A5CC4FF,
                "提示条图标",
            ),
            (
                dark().accent,
                light().accent,
                0x5B6FD9FF,
                0x4A5CC4FF,
                "主按钮底",
            ),
            (
                dark().accent_hover,
                light().accent_hover,
                0x6C7FF2FF,
                0x3F50AFFF,
                "主按钮悬停",
            ),
            (
                dark().on_accent,
                light().on_accent,
                0xFFFFFFFF,
                0xFFFFFFFF,
                "主按钮文字",
            ),
            (
                dark().tag_new_fill,
                light().tag_new_fill,
                0x7C8EFF29,
                0xEEF0FBFF,
                "新增标签底",
            ),
            (
                dark().tag_new_text,
                light().tag_new_text,
                0xA9B6FFFF,
                0x4A5CC4FF,
                "新增标签字",
            ),
            (
                dark().tag_improve_fill,
                light().tag_improve_fill,
                0x34C75929,
                0xE9F5ECFF,
                "改进标签底",
            ),
            (
                dark().tag_improve_text,
                light().tag_improve_text,
                0x7ED99AFF,
                0x1D6B3AFF,
                "改进标签字",
            ),
            (
                dark().tag_fix_fill,
                light().tag_fix_fill,
                0xFFFFFF14,
                0xECECF0FF,
                "修复标签底",
            ),
            (
                dark().tag_fix_text,
                light().tag_fix_text,
                0xA2AAB4FF,
                0x5F6774FF,
                "修复标签字",
            ),
            (
                dark().progress_track,
                light().progress_track,
                0xFFFFFF1A,
                0x00000014,
                "进度条轨道",
            ),
            (
                dark().error_text,
                light().error_text,
                0xF87171FF,
                0xB91C1CFF,
                "错误文本",
            ),
            (
                dark().warn_text,
                light().warn_text,
                0xF0B357FF,
                0xB45309FF,
                "提示块文本",
            ),
            (
                dark().warn_fill,
                light().warn_fill,
                0xF59E0B29,
                0xF59E0B1F,
                "提示块底",
            ),
            (
                dark().ghost_text,
                light().ghost_text,
                0x8B929AFF,
                0x6B7280FF,
                "幽灵按钮文本",
            ),
        ];
        for (d, l, de, le, name) in rows {
            assert_eq!(d, c(de), "{name} 深色");
            assert_eq!(l, c(le), "{name} 浅色");
        }
    }

    #[test]
    fn palette_selects_dark_or_light_table() {
        assert_eq!(palette(true).banner_fill, dark().banner_fill);
        assert_eq!(palette(true).accent, dark().accent);
        assert_eq!(palette(false).banner_fill, light().banner_fill);
        assert_eq!(palette(false).accent, light().accent);
    }
}
