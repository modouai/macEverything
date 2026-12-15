//! 更新提示条绘制件：悬浮条下沿提示条（高 36）与完整窗口标题栏紧凑胶囊。
//!
//! 只做绘制与命中返回动作；状态读取与动作落地由调用方负责。

use eframe::egui;

use crate::i18n;
use crate::ui::font as ui_font;
use crate::ui::tokens as tk;
use crate::ui::update_tokens::UpdatePalette;

/// 悬浮条下沿提示条高度。
#[allow(dead_code)]
pub const BAR_H: f32 = 36.0;
/// 标题栏胶囊高度。
#[allow(dead_code)]
pub const CHIP_H: f32 = 24.0;

/// 提示条命中动作。
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)]
pub enum BannerAction {
    Open,
    Skip(String),
}

/// 悬浮条提示条内部矩形（纯计算，单测钉住）。
#[derive(Debug, Clone, Copy, PartialEq)]
#[allow(dead_code)]
pub struct BannerLayout {
    pub icon: egui::Rect,
    pub text_left: f32,
    pub text_right: f32,
    pub action: egui::Rect,
    pub dismiss: egui::Rect,
    /// 非 × 区域（点它 = 打开更新窗口）。
    pub open: egui::Rect,
}

#[allow(dead_code)]
pub fn palette_banner_layout(rect: egui::Rect, action_w: f32, pad_x: f32) -> BannerLayout {
    let cy = rect.center().y;
    let dismiss = egui::Rect::from_center_size(
        egui::pos2(rect.right() - pad_x - 10.0, cy),
        egui::vec2(20.0, 20.0),
    );
    let action = egui::Rect::from_center_size(
        egui::pos2(dismiss.left() - 10.0 - action_w / 2.0, cy),
        egui::vec2(action_w, 24.0),
    );
    let icon = egui::Rect::from_center_size(
        egui::pos2(rect.left() + pad_x + 8.0, cy),
        egui::vec2(16.0, 16.0),
    );
    BannerLayout {
        icon,
        text_left: icon.right() + 10.0,
        text_right: action.left() - 10.0,
        action,
        dismiss,
        open: egui::Rect::from_min_max(rect.min, egui::pos2(dismiss.left(), rect.bottom())),
    }
}

/// 标题栏胶囊内部矩形（纯计算，单测钉住）。
#[derive(Debug, Clone, Copy, PartialEq)]
#[allow(dead_code)]
pub struct ChipLayout {
    pub chip: egui::Rect,
    pub icon: egui::Rect,
    pub text_left: f32,
    pub action: egui::Rect,
    pub dismiss: egui::Rect,
}

/// 胶囊位于 `bar` 垂直居中、`gear_left` 左侧 8pt 处。
#[allow(dead_code)]
pub fn title_chip_layout(
    bar: egui::Rect,
    gear_left: f32,
    text_w: f32,
    action_label_w: f32,
) -> ChipLayout {
    let action_w = action_label_w + 16.0; // 左右各 8
    let chip_w = 8.0 + 14.0 + 6.0 + text_w + 6.0 + action_w + 6.0 + 18.0 + 4.0;
    let chip = egui::Rect::from_min_size(
        egui::pos2(gear_left - 8.0 - chip_w, bar.center().y - CHIP_H / 2.0),
        egui::vec2(chip_w, CHIP_H),
    );
    let cy = chip.center().y;
    let dismiss = egui::Rect::from_center_size(
        egui::pos2(chip.right() - 4.0 - 9.0, cy),
        egui::vec2(18.0, 18.0),
    );
    let action = egui::Rect::from_center_size(
        egui::pos2(dismiss.left() - 6.0 - action_w / 2.0, cy),
        egui::vec2(action_w, 20.0),
    );
    let icon = egui::Rect::from_center_size(
        egui::pos2(chip.left() + 8.0 + 7.0, cy),
        egui::vec2(14.0, 14.0),
    );
    ChipLayout {
        chip,
        icon,
        text_left: icon.right() + 6.0,
        action,
        dismiss,
    }
}

/// 文本宽度（指定基准 pt，经全局字号倍率；提示条与标题栏胶囊共用）。
#[allow(dead_code)]
pub fn text_width_at(ui: &egui::Ui, text: &str, base: f32) -> f32 {
    ui.painter()
        .layout_no_wrap(
            text.to_owned(),
            ui_font::id(base),
            egui::Color32::PLACEHOLDER,
        )
        .size()
        .x
}

/// 圆内上箭头（16×16 单位坐标）。
#[allow(dead_code)]
pub fn draw_update_icon(painter: &egui::Painter, rect: egui::Rect, color: egui::Color32) {
    let stroke = egui::Stroke::new(1.6, color);
    painter.circle_stroke(rect.center(), rect.width() * 0.44, stroke);
    let c = rect.center();
    let r = rect.width() * 0.22;
    painter.line_segment([egui::pos2(c.x, c.y + r), egui::pos2(c.x, c.y - r)], stroke);
    painter.line_segment(
        [
            egui::pos2(c.x - r * 0.85, c.y - r * 0.1),
            egui::pos2(c.x, c.y - r),
        ],
        stroke,
    );
    painter.line_segment(
        [
            egui::pos2(c.x + r * 0.85, c.y - r * 0.1),
            egui::pos2(c.x, c.y - r),
        ],
        stroke,
    );
}

/// × 图标（用于提示条与胶囊）。
#[allow(dead_code)]
pub fn draw_close_icon(painter: &egui::Painter, rect: egui::Rect, color: egui::Color32) {
    let stroke = egui::Stroke::new(1.6, color);
    let r = rect.width() * 0.26;
    let c = rect.center();
    painter.line_segment(
        [egui::pos2(c.x - r, c.y - r), egui::pos2(c.x + r, c.y + r)],
        stroke,
    );
    painter.line_segment(
        [egui::pos2(c.x + r, c.y - r), egui::pos2(c.x - r, c.y + r)],
        stroke,
    );
}

#[allow(dead_code)]
fn paint_action(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    label: &str,
    label_pt: f32,
    radius: u8,
    up: &UpdatePalette,
    id_salt: &str,
) -> bool {
    let resp = ui.interact(rect, ui.scope_id().with(id_salt), egui::Sense::click());
    let fill = if resp.is_pointer_button_down_on() || resp.hovered() {
        up.accent_hover
    } else {
        up.accent
    };
    ui.painter()
        .rect_filled(rect, egui::CornerRadius::same(radius), fill);
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        ui_font::id(label_pt),
        up.on_accent,
    );
    let clicked = resp.clicked();
    let _ = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    clicked
}

/// 悬浮条下沿提示条：占满 `panel_w` × 36，返回命中动作。
#[allow(dead_code)]
pub fn draw_palette_banner(
    ui: &mut egui::Ui,
    panel_w: f32,
    version: &str,
    up: &UpdatePalette,
    text_color: egui::Color32,
    hover_fill: egui::Color32,
    secondary_color: egui::Color32,
) -> Option<BannerAction> {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(panel_w, BAR_H), egui::Sense::hover());
    // 底角随面板圆角裁切（设计 §4.4）。
    ui.painter().rect_filled(
        rect,
        egui::CornerRadius {
            nw: 0,
            ne: 0,
            sw: tk::PANEL_RADIUS,
            se: tk::PANEL_RADIUS,
        },
        up.banner_fill,
    );
    let label = i18n::s().update_action_update_now;
    let action_w = text_width_at(ui, label, 12.0) + 20.0;
    let l = palette_banner_layout(rect, action_w, 20.0);
    draw_update_icon(ui.painter(), l.icon, up.banner_icon);
    let text = i18n::format::update_available(version);
    let text_rect = egui::Rect::from_min_max(
        egui::pos2(l.text_left, rect.top()),
        egui::pos2(l.text_right.max(l.text_left), rect.bottom()),
    );
    // 超长文案硬裁切、不加省略号：最小面板宽度下文案区空间充足。
    ui.painter().with_clip_rect(text_rect).text(
        egui::pos2(l.text_left, rect.center().y),
        egui::Align2::LEFT_CENTER,
        text,
        ui_font::id(13.0),
        text_color,
    );
    // 命中注册顺序决定 egui 顶层归属：空白区 open 先注册，动作按钮覆盖其上，
    // × 最后注册以在边界处胜出。
    let open = ui.interact(
        l.open,
        ui.scope_id().with("update-bar-open"),
        egui::Sense::click(),
    );
    let open_clicked = open.clicked();
    let _ = open.on_hover_cursor(egui::CursorIcon::PointingHand);
    let action_clicked = paint_action(ui, l.action, label, 12.0, 6, up, "update-bar-action");
    let dismiss = ui.interact(
        l.dismiss,
        ui.scope_id().with("update-bar-dismiss"),
        egui::Sense::click(),
    );
    if dismiss.hovered() {
        ui.painter()
            .rect_filled(l.dismiss, egui::CornerRadius::same(4), hover_fill);
    }
    draw_close_icon(ui.painter(), l.dismiss.shrink(4.0), secondary_color);
    let dismiss_clicked = dismiss.clicked();
    let _ = dismiss.on_hover_cursor(egui::CursorIcon::PointingHand);
    if dismiss_clicked {
        return Some(BannerAction::Skip(version.to_owned()));
    }
    if action_clicked || open_clicked {
        return Some(BannerAction::Open);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_banner_layout_places_action_and_dismiss_at_right_edge() {
        let rect = egui::Rect::from_min_size(egui::pos2(0.0, 100.0), egui::vec2(700.0, 36.0));
        let l = palette_banner_layout(rect, 64.0, 20.0);
        assert_eq!(l.dismiss.right(), 680.0);
        assert!((l.dismiss.center().y - 118.0).abs() < 0.01);
        assert_eq!(l.action.right(), l.dismiss.left() - 10.0);
        assert_eq!(l.action.height(), 24.0);
        assert_eq!(l.icon.left(), 20.0);
        assert_eq!(l.text_left, l.icon.right() + 10.0);
        assert!(l.text_right < l.action.left());
        assert_eq!(l.open.left(), rect.left());
        assert_eq!(l.open.right(), l.dismiss.left());
    }

    #[test]
    fn title_chip_layout_sits_left_of_gear_and_centers_in_titlebar() {
        let bar = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1080.0, 32.0));
        let gear_left = 1080.0 - 20.0 - 28.0;
        let l = title_chip_layout(bar, gear_left, 120.0, 48.0);
        assert_eq!(l.chip.right(), gear_left - 8.0);
        assert_eq!(l.chip.height(), 24.0);
        assert!((l.chip.center().y - 16.0).abs() < 0.01);
        assert_eq!(l.icon.left(), l.chip.left() + 8.0);
        assert_eq!(l.icon.width(), 14.0);
        assert_eq!(l.text_left - l.icon.right(), 6.0);
        assert_eq!(l.action.left() - l.text_left, 120.0 + 6.0);
        assert_eq!(l.action.height(), 20.0);
        assert_eq!(l.dismiss.left() - l.action.right(), 6.0);
        assert_eq!(l.dismiss.width(), 18.0);
        assert_eq!(l.dismiss.height(), 18.0);
        assert_eq!(l.chip.right() - l.dismiss.right(), 4.0);
    }
}
