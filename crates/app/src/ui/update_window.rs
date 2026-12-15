//! 更新窗口（deferred 视口，常驻注册，隐藏走 Visible(false)）。
//!
//! 宽 520 固定；44px 标题栏（原生交通灯浮于其上，标题居中，与设置窗同款）。
//! 窗口底/文本/卡片/控件取 `settings_tokens`，更新专属配色取 `update_tokens`。

use std::cell::RefCell;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use eframe::egui;

use crate::i18n;
use crate::platform;
use crate::ui::font as ui_font;
use crate::ui::settings_tokens::{self as st, SettingsPalette};
use crate::ui::theme;
use crate::ui::update_tokens::{self, UpdatePalette};
use crate::update::state::CloseResult;
use crate::update::{self, UpdatePhase};

use super::{
    apply_skip_version, idle, lock_shared, spawn_update_check, spawn_update_download, Shared,
};

pub const UPDATE_W: f32 = 520.0;
pub const UPDATE_H: f32 = 500.0;
const PAD_X: f32 = 24.0;
const HEADER_H: f32 = 56.0 + 14.0;
const NOTES_MAX_H: f32 = 260.0;
const NOTES_PAD_X: f32 = 16.0;
const NOTES_PAD_Y: f32 = 14.0;
const NOTES_GAP: f32 = 12.0;
const NOTES_CARD_RADIUS: u8 = 10;
const LINK_H: f32 = 18.0;
const LINK_GAP: f32 = 12.0;
const STATE_GAP: f32 = 8.0;
const STATUS_LINE_H: f32 = 18.0;
const PROGRESS_BAR_H: f32 = 6.0;
const PROGRESS_META_GAP: f32 = 8.0;
const PROGRESS_BLOCK_H: f32 = PROGRESS_BAR_H + PROGRESS_META_GAP + STATUS_LINE_H;
const WARN_PAD_X: f32 = 10.0;
const WARN_PAD_Y: f32 = 7.0;
const BUTTON_H: f32 = 28.0;
const BUTTON_PAD_X: f32 = 12.0;
const BUTTON_GAP: f32 = 8.0;
/// 左侧幽灵按钮左缘相对 body 左缘的外伸量（按钮内再垫内边距，文字落在 body 内）。
const GHOST_LEFT_INSET: f32 = 6.0;
/// 说明条目标签底板水平/垂直内边距、标签-文本间距与条目间距（对齐原型定稿 8）。
const TAG_PAD_X: i8 = 6;
const TAG_PAD_Y: i8 = 1;
const TAG_GAP: f32 = 8.0;
/// 版本组：版本号与日期间距、标题行与条目间距、跨版本组分隔线上下留白（对齐原型定稿）。
const VERSION_GAP: f32 = 8.0;
const NOTES_ITEM_GAP: f32 = 8.0;
const NOTES_GROUP_GAP: f32 = 10.0;

pub fn viewport_id() -> egui::ViewportId {
    egui::ViewportId::from_hash_of("update-window")
}

/// 视口 builder（常量；每 pass 传同一份）。
pub fn builder() -> egui::ViewportBuilder {
    egui::ViewportBuilder::default()
        .with_title(crate::i18n::s().update_window_title)
        .with_inner_size([UPDATE_W, UPDATE_H])
        .with_min_inner_size([UPDATE_W, UPDATE_H])
        .with_max_inner_size([UPDATE_W, UPDATE_H])
        .with_resizable(false)
        .with_title_shown(false)
        .with_titlebar_shown(false)
        .with_fullsize_content_view(true)
        .with_has_shadow(true)
        .with_visible(false)
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum WindowAction {
    Install,
    Retry,
    Recheck,
    Cancel,
    Later,
    Skip(String),
    OpenDownloadPage,
    OpenChangelog,
}

enum IconCache {
    Uninit,
    /// 取 bundle 路径/图标失败：负缓存，避免每帧重试 NSWorkspace。
    Missing,
    Ready(egui::TextureHandle),
}

thread_local! {
    static ICON_TEX: RefCell<IconCache> = const { RefCell::new(IconCache::Uninit) };
}

/// 取应用图标纹理（一次性探测并缓存成功/失败结果；失败返回 None，调用方画占位块）。
fn app_icon_texture(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    let cached = ICON_TEX.with(|c| match &*c.borrow() {
        IconCache::Ready(tex) => Some(Some(tex.clone())),
        IconCache::Missing => Some(None),
        IconCache::Uninit => None,
    });
    if let Some(hit) = cached {
        return hit;
    }
    let rgba = platform::current_bundle_path().and_then(|bundle| {
        let key = bundle.to_string_lossy().into_owned();
        let rgba = platform::app_icon_rgba(&key)?;
        (rgba.len() == 64 * 64 * 4).then_some(rgba)
    });
    let Some(rgba) = rgba else {
        ICON_TEX.with(|c| *c.borrow_mut() = IconCache::Missing);
        return None;
    };
    let image = egui::ColorImage::from_rgba_premultiplied([64, 64], &rgba);
    let tex = ctx.load_texture("update-app-icon", image, egui::TextureOptions::LINEAR);
    ICON_TEX.with(|c| *c.borrow_mut() = IconCache::Ready(tex.clone()));
    Some(tex)
}

fn text_width(ui: &egui::Ui, text: &str, base: f32) -> f32 {
    ui.painter()
        .layout_no_wrap(
            text.to_owned(),
            ui_font::id(base),
            egui::Color32::PLACEHOLDER,
        )
        .size()
        .x
}

fn line_height(ui: &egui::Ui, base: f32) -> f32 {
    ui.painter()
        .layout_no_wrap(
            "Ag".to_owned(),
            ui_font::id(base),
            egui::Color32::PLACEHOLDER,
        )
        .size()
        .y
}

/// 更新说明内容（与 `measure_notes_height` 同一版式，改动须两处同步）。
fn draw_notes_content(
    ui: &mut egui::Ui,
    newer: &[update::Release],
    en: bool,
    pal: &SettingsPalette,
    up: &UpdatePalette,
) {
    for (gi, rel) in newer.iter().enumerate() {
        if gi > 0 {
            ui.add_space(NOTES_GROUP_GAP);
            let r = ui.available_rect_before_wrap();
            ui.painter().rect_filled(
                egui::Rect::from_min_size(r.min, egui::vec2(r.width(), 1.0)),
                egui::CornerRadius::ZERO,
                pal.divider,
            );
            // 分隔线占 1px；与测量口径 10 + 1 + 10 一致（线画在光标处不自动推进）。
            ui.add_space(1.0 + NOTES_GROUP_GAP);
        }
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(format!("v{}", rel.version))
                    .font(ui_font::id(13.0))
                    .color(pal.text_primary)
                    .strong(),
            );
            if !rel.date.is_empty() {
                ui.add_space(VERSION_GAP);
                ui.label(
                    egui::RichText::new(&rel.date)
                        .font(ui_font::id(11.5))
                        .color(pal.text_secondary),
                );
            }
        });
        ui.add_space(VERSION_GAP);
        for (ii, item) in rel.notes.for_lang(en).iter().enumerate() {
            if ii > 0 {
                ui.add_space(NOTES_ITEM_GAP);
            }
            ui.horizontal_top(|ui| {
                if let Some(tag) = update::note_tag_text(item.tag) {
                    let (bg, fg) = match item.tag {
                        update::NoteTag::New => (up.tag_new_fill, up.tag_new_text),
                        update::NoteTag::Improve => (up.tag_improve_fill, up.tag_improve_text),
                        update::NoteTag::Fix => (up.tag_fix_fill, up.tag_fix_text),
                        update::NoteTag::Other => (up.tag_fix_fill, up.tag_fix_text),
                    };
                    egui::Frame::NONE
                        .fill(bg)
                        .corner_radius(egui::CornerRadius::same(5))
                        .inner_margin(egui::Margin::symmetric(TAG_PAD_X, TAG_PAD_Y))
                        .show(ui, |ui| {
                            ui.label(egui::RichText::new(tag).font(ui_font::id(11.0)).color(fg));
                        });
                    ui.add_space(TAG_GAP);
                }
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(&item.text)
                            .font(ui_font::id(13.0))
                            .color(pal.text_primary),
                    )
                    .wrap(),
                );
            });
        }
    }
}

/// 说明卡内容的自然高度（不含卡片上下内边距；全部用 painter 按卡片内宽实测换行）。
fn measure_notes_height(ui: &egui::Ui, newer: &[update::Release], en: bool, inner_w: f32) -> f32 {
    let line13 = line_height(ui, 13.0);
    let line11 = line_height(ui, 11.0);
    // 版本行用 `Ui::horizontal`：其初始高度为 `spacing.interact_size.y`（不小于 13pt 行高）。
    let version_row_h = line13.max(ui.spacing().interact_size.y);
    let mut h = 0.0_f32;
    for (gi, rel) in newer.iter().enumerate() {
        if gi > 0 {
            h += NOTES_GROUP_GAP + 1.0 + NOTES_GROUP_GAP; // 分隔线上下留白 + 1px 线
        }
        h += version_row_h + VERSION_GAP; // 版本行 + 与条目的间距
        for (ii, item) in rel.notes.for_lang(en).iter().enumerate() {
            if ii > 0 {
                h += NOTES_ITEM_GAP;
            }
            let (tag_w, tag_h) = match update::note_tag_text(item.tag) {
                Some(tag) => (
                    text_width(ui, tag, 11.0) + f32::from(TAG_PAD_X) * 2.0,
                    line11 + f32::from(TAG_PAD_Y) * 2.0,
                ),
                None => (0.0, 0.0),
            };
            let gap = if tag_w > 0.0 { TAG_GAP } else { 0.0 };
            let wrap_w = (inner_w - tag_w - gap).max(1.0);
            let text_h = ui
                .painter()
                .layout(
                    item.text.clone(),
                    ui_font::id(13.0),
                    egui::Color32::PLACEHOLDER,
                    wrap_w,
                )
                .size()
                .y;
            h += tag_h.max(text_h);
        }
    }
    h
}

/// 垂直布局几何（纯计算，单测钉住无重叠）。
#[derive(Debug, Clone, Copy, PartialEq)]
struct VerticalLayout {
    /// 更新说明卡矩形（None = 无说明条目）。
    notes: Option<egui::Rect>,
    /// 更新日志链接行矩形。
    link: egui::Rect,
    /// 底部状态块（None = 无状态块）。
    state: Option<egui::Rect>,
    /// 按钮行顶部 y。
    buttons_y: f32,
}

/// 从底向上排：按钮行（28）→ 间距 8 → 状态块（高 `state_h`）→ 间距 12 → 链接行（18）
/// → 间距 12 → 说明卡（自然高度 + 上下内边距，clamp 到剩余空间与 `NOTES_MAX_H`）。
fn layout_vertical(
    body: egui::Rect,
    header_h: f32,
    notes_natural_h: Option<f32>,
    state_h: f32,
) -> VerticalLayout {
    let buttons_y = body.bottom() - BUTTON_H;
    let state = (state_h > 0.0).then(|| {
        let bottom = buttons_y - STATE_GAP;
        egui::Rect::from_min_max(
            egui::pos2(body.left(), bottom - state_h),
            egui::pos2(body.right(), bottom),
        )
    });
    let bottom_top = state.map_or(buttons_y, |r| r.top());
    let link_bottom = bottom_top - LINK_GAP;
    let link = egui::Rect::from_min_size(
        egui::pos2(body.left(), link_bottom - LINK_H),
        egui::vec2(body.width(), LINK_H),
    );
    let notes = notes_natural_h.map(|natural| {
        let top = body.top() + header_h;
        let remaining = (link.top() - NOTES_GAP - top).max(0.0);
        let max_h = remaining.min(NOTES_MAX_H);
        let h = (natural + NOTES_PAD_Y * 2.0).min(max_h).max(0.0);
        egui::Rect::from_min_size(egui::pos2(body.left(), top), egui::vec2(body.width(), h))
    });
    VerticalLayout {
        notes,
        link,
        state,
        buttons_y,
    }
}

fn notes_inner_height(card: egui::Rect) -> f32 {
    (card.height() - NOTES_PAD_Y * 2.0).max(0.0)
}

#[derive(Clone, Copy, PartialEq)]
enum BtnStyle {
    Primary,
    Soft,
    Ghost,
}

#[derive(Clone, Copy)]
struct BtnState {
    enabled: bool,
    hovered: bool,
    pressed: bool,
}

impl BtnState {
    fn enabled(hovered: bool, pressed: bool) -> Self {
        Self {
            enabled: true,
            hovered,
            pressed,
        }
    }

    fn disabled() -> Self {
        Self {
            enabled: false,
            hovered: false,
            pressed: false,
        }
    }
}

fn button_colors(
    style: BtnStyle,
    pal: &SettingsPalette,
    up: &UpdatePalette,
    state: BtnState,
) -> (egui::Color32, egui::Color32) {
    let (base_fill, text_color) = match style {
        BtnStyle::Primary => (up.accent, up.on_accent),
        BtnStyle::Soft => (pal.control_fill, pal.control_text),
        BtnStyle::Ghost => (egui::Color32::TRANSPARENT, up.ghost_text),
    };
    let fill = if !state.enabled {
        base_fill
    } else if style == BtnStyle::Ghost {
        if state.hovered {
            pal.control_fill
        } else {
            base_fill
        }
    } else if state.pressed || state.hovered {
        match style {
            BtnStyle::Primary => up.accent_hover,
            _ => pal.control_fill.gamma_multiply(1.5),
        }
    } else {
        base_fill
    };
    if state.enabled {
        (fill, text_color)
    } else {
        (fill.gamma_multiply(0.5), text_color.gamma_multiply(0.5))
    }
}

fn paint_button(
    ui: &egui::Ui,
    rect: egui::Rect,
    label: &str,
    style: BtnStyle,
    pal: &SettingsPalette,
    up: &UpdatePalette,
    state: BtnState,
) {
    let (fill, text_color) = button_colors(style, pal, up, state);
    ui.painter()
        .rect_filled(rect, egui::CornerRadius::same(7), fill);
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        ui_font::id(13.0),
        text_color,
    );
}

fn button(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    label: &str,
    style: BtnStyle,
    pal: &SettingsPalette,
    up: &UpdatePalette,
    id_salt: &str,
) -> bool {
    let resp = ui.interact(rect, ui.scope_id().with(id_salt), egui::Sense::click());
    let clicked = resp.clicked();
    paint_button(
        ui,
        rect,
        label,
        style,
        pal,
        up,
        BtnState::enabled(resp.hovered(), resp.is_pointer_button_down_on()),
    );
    let _ = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    clicked
}

/// 计算一枚按钮的矩形：左侧按钮贴 body 左缘外 6（幽灵按钮文字内缩），
/// 右侧按钮依调用顺序从右往左排（`x_right` 逐项左移）。
fn place_button(
    body: egui::Rect,
    y_buttons: f32,
    w: f32,
    left: bool,
    x_right: &mut f32,
) -> egui::Rect {
    if left {
        egui::Rect::from_min_size(
            egui::pos2(body.left() - GHOST_LEFT_INSET, y_buttons),
            egui::vec2(w, BUTTON_H),
        )
    } else {
        let rect =
            egui::Rect::from_min_size(egui::pos2(*x_right - w, y_buttons), egui::vec2(w, BUTTON_H));
        *x_right = rect.left() - BUTTON_GAP;
        rect
    }
}

/// 按 `draw_buttons` 的调用顺序计算整行按钮矩形（与 `place_button` 同一排版规则）。
fn button_rects(body: egui::Rect, y_buttons: f32, widths: &[(f32, bool)]) -> Vec<egui::Rect> {
    let mut x_right = body.right();
    widths
        .iter()
        .map(|(w, left)| place_button(body, y_buttons, *w, *left, &mut x_right))
        .collect()
}

/// 视口 pass：绘制窗口并在锁外落地动作。
pub fn draw(ui: &mut egui::Ui, shared: &Arc<Mutex<Shared>>) {
    let ctx = ui.ctx().clone();
    // 隐藏期不绘制（理由同设置/根视口：避免空 pass 重新长字形图集）。
    if platform::update_window_visible() == Some(false) {
        return;
    }
    idle::note_viewport_activity(&ctx);

    // 关闭请求（红点 / ⌘W / Esc）：下载中=取消并隐藏；校验/安装中=拒绝；其余=隐藏。
    let cmd_w = ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::W));
    let esc = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
    let close_requested = ctx.input(|i| i.viewport().close_requested());
    if close_requested || cmd_w || esc {
        let result = lock_shared(shared).update.close_window();
        match result {
            CloseResult::Refused => {
                ctx.send_viewport_cmd_to(viewport_id(), egui::ViewportCommand::CancelClose);
            }
            CloseResult::Hide | CloseResult::Cancelled => finish_hide(&ctx),
        }
    }

    // 可见期跟随系统外观：先应用主题再取本帧调色板，避免换主题当帧仍用旧色。
    let now = Instant::now();
    let theme_changed = lock_shared(shared).theme.maybe_apply(&ctx, now);
    if theme_changed {
        // `set_theme` 只改偏好；显式排一帧让本视口按新主题出图。
        ctx.request_repaint_of(viewport_id());
    }
    let dark = ui.visuals().dark_mode;
    let pal = st::palette(dark);
    let up = update_tokens::palette(dark);
    ui.painter()
        .rect_filled(ui.max_rect(), egui::CornerRadius::ZERO, pal.window_fill);

    // 标题栏（44）：拖拽区 + 居中标题（与设置窗同款）。
    let bar = egui::Rect::from_min_size(
        ui.max_rect().min,
        egui::vec2(ui.max_rect().width(), st::TITLEBAR_H),
    );
    let drag_rect = egui::Rect::from_min_max(
        egui::pos2(bar.left() + st::TRAFFIC_LIGHTS_RESERVE, bar.top()),
        bar.max,
    );
    let drag = ui.interact(
        drag_rect,
        ui.scope_id().with("update-titlebar-drag"),
        egui::Sense::click_and_drag(),
    );
    if drag.drag_started() {
        ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
    }
    ui.painter().text(
        bar.center(),
        egui::Align2::CENTER_CENTER,
        i18n::s().update_window_title,
        ui_font::id(st::TITLE_FONT),
        pal.text_primary,
    );

    // 快照（锁内复制，绘制与动作落地都在锁外）。
    let (phase, release, eligibility, open, job_active) = {
        let s = lock_shared(shared);
        (
            s.update.phase().clone(),
            s.update.release().cloned(),
            s.update.eligibility().cloned(),
            s.update.window_open(),
            s.update.job_active(),
        )
    };
    if !open {
        return;
    }
    // 可见期主题节流探帧（隐藏守卫在上方早退，不破全隐零帧红线）。
    ctx.request_repaint_after(theme::CHECK_INTERVAL);

    let body = egui::Rect::from_min_max(
        egui::pos2(ui.max_rect().left() + PAD_X, bar.bottom() + 4.0),
        egui::pos2(ui.max_rect().right() - PAD_X, ui.max_rect().bottom() - 20.0),
    );
    let version = match &phase {
        UpdatePhase::Available { version }
        | UpdatePhase::Verifying { version }
        | UpdatePhase::Installing { version }
        | UpdatePhase::DownloadFailed { version, .. } => version.clone(),
        _ => release
            .as_ref()
            .map(|r| r.target.version.clone())
            .unwrap_or_default(),
    };

    // 头部：应用图标 56×56 + 标题 + 副标题
    let icon_rect =
        egui::Rect::from_min_size(egui::pos2(body.left(), body.top()), egui::vec2(56.0, 56.0));
    if let Some(tex) = app_icon_texture(&ctx) {
        ui.painter().image(
            tex.id(),
            icon_rect,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            egui::Color32::WHITE,
        );
    } else {
        ui.painter().rect_filled(
            icon_rect,
            egui::CornerRadius::same(st::WINDOW_RADIUS),
            up.accent,
        );
    }
    if !version.is_empty() {
        let title = i18n::format::update_available(&version);
        ui.painter().text(
            egui::pos2(icon_rect.right() + 14.0, body.top() + 18.0),
            egui::Align2::LEFT_CENTER,
            &title,
            ui_font::id(17.0),
            pal.text_primary,
        );
    }
    if let Some(rel) = release.as_ref() {
        let meta = i18n::format::release_meta(&rel.target.date, rel.target.size);
        if !meta.is_empty() {
            ui.painter().text(
                egui::pos2(icon_rect.right() + 14.0, body.top() + 38.0),
                egui::Align2::LEFT_CENTER,
                &meta,
                ui_font::id(12.0),
                pal.text_secondary,
            );
        }
    }

    // 垂直度量与布局：从底向上排，说明卡吃剩余空间（≤ NOTES_MAX_H，超出滚动）。
    let newer = release.as_ref().map(|r| r.newer.as_slice()).unwrap_or(&[]);
    let en = matches!(i18n::lang(), i18n::Lang::En);
    let blocked = match &eligibility {
        Some(Err(block)) => Some(*block),
        _ => None,
    };
    let pending = eligibility.is_none() && release.is_some();
    let notes_natural = (!newer.is_empty())
        .then(|| measure_notes_height(ui, newer, en, body.width() - NOTES_PAD_X * 2.0));
    // 告示只属于可用版本相；其他阶段不允许残留旧 release/eligibility 影响布局。
    let warn = if matches!(&phase, UpdatePhase::Available { .. }) && !pending {
        blocked.map(|block| {
            let notice = update::install_block_text(block);
            ui.painter().layout(
                notice.to_owned(),
                ui_font::id(12.0),
                up.warn_text,
                body.width() - WARN_PAD_X * 2.0,
            )
        })
    } else {
        None
    };
    let state_h = match &phase {
        UpdatePhase::Downloading { .. } => PROGRESS_BLOCK_H,
        UpdatePhase::Verifying { .. }
        | UpdatePhase::Installing { .. }
        | UpdatePhase::DownloadFailed { .. }
        | UpdatePhase::Checking
        | UpdatePhase::Failed
        | UpdatePhase::Idle
        | UpdatePhase::UpToDate => STATUS_LINE_H,
        UpdatePhase::Available { .. } => {
            warn.as_ref().map_or(0.0, |g| g.size().y + WARN_PAD_Y * 2.0)
        }
    };
    let layout = layout_vertical(body, HEADER_H, notes_natural, state_h);

    // 更新说明卡（高度自适应内容，clamp 到剩余空间与上限 260，超出滚动）
    if let Some(card) = layout.notes {
        if card.height() > 0.0 {
            ui.painter().rect_filled(
                card,
                egui::CornerRadius::same(NOTES_CARD_RADIUS),
                pal.card_fill,
            );
            let inner_h = notes_inner_height(card);
            if inner_h > 0.0 {
                let mut child = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(card.shrink2(egui::vec2(NOTES_PAD_X, NOTES_PAD_Y)))
                        .layout(egui::Layout::top_down(egui::Align::LEFT)),
                );
                child.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                egui::ScrollArea::vertical()
                    .id_salt("update-notes")
                    .max_height(inner_h)
                    .show(&mut child, |ui| {
                        draw_notes_content(ui, newer, en, &pal, &up);
                    });
            }
        }
    }

    // 链接行
    let link_label = i18n::s().update_link_changelog;
    let link_w = text_width(ui, link_label, 12.0) + 14.0;
    let link_rect = egui::Rect::from_min_size(layout.link.min, egui::vec2(link_w, LINK_H));
    let link = ui.interact(
        link_rect,
        ui.scope_id().with("update-changelog"),
        egui::Sense::click(),
    );
    let link_hovered = link.hovered();
    let link_clicked = link.clicked();
    let link_color = if link_hovered {
        pal.text_primary
    } else {
        pal.text_secondary
    };
    ui.painter().text(
        link_rect.left_center(),
        egui::Align2::LEFT_CENTER,
        format!("{link_label} ↗"),
        ui_font::id(12.0),
        link_color,
    );
    let underline_y = link_rect.bottom() - 2.0;
    ui.painter().line_segment(
        [
            egui::pos2(link_rect.left(), underline_y),
            egui::pos2(link_rect.right(), underline_y),
        ],
        egui::Stroke::new(1.0, link_color.gamma_multiply(0.6)),
    );
    let mut actions: Vec<WindowAction> = Vec::new();
    if link_clicked {
        actions.push(WindowAction::OpenChangelog);
    }
    let _ = link.on_hover_cursor(egui::CursorIcon::PointingHand);

    // 按钮区（底部对齐）；状态块位于按钮行上方，几何由 `layout_vertical` 统一分配。
    let actions_y = layout.buttons_y;
    let mut draw_buttons = |ui: &mut egui::Ui,
                            y_buttons: f32,
                            defs: &[(&str, BtnStyle, bool, WindowAction)],
                            enabled: bool| {
        let widths: Vec<(f32, bool)> = defs
            .iter()
            .map(|(label, _, left, _)| (text_width(ui, label, 13.0) + BUTTON_PAD_X * 2.0, *left))
            .collect();
        let rects = button_rects(body, y_buttons, &widths);
        for ((label, style, _, action), rect) in defs.iter().zip(rects) {
            let clicked = if enabled {
                button(ui, rect, label, *style, &pal, &up, label)
            } else {
                paint_button(ui, rect, label, *style, &pal, &up, BtnState::disabled());
                false
            };
            if clicked {
                actions.push(action.clone());
            }
        }
    };

    match &phase {
        UpdatePhase::Downloading { received, total } => {
            // 进度条（高 6）+ 8 间距 + 文案行 + 取消
            let ratio = if *total > 0 {
                (*received as f32 / *total as f32).clamp(0.0, 1.0)
            } else {
                0.0
            };
            if let Some(state_rect) = layout.state {
                let track = egui::Rect::from_min_size(
                    egui::pos2(body.left(), state_rect.top()),
                    egui::vec2(body.width(), PROGRESS_BAR_H),
                );
                ui.painter()
                    .rect_filled(track, egui::CornerRadius::same(3), up.progress_track);
                if ratio > 0.0 {
                    let fill = egui::Rect::from_min_size(
                        track.min,
                        egui::vec2(track.width() * ratio, track.height()),
                    );
                    ui.painter()
                        .rect_filled(fill, egui::CornerRadius::same(3), up.accent);
                }
                let pct = (ratio * 100.0).round() as u32;
                let meta_y = track.bottom() + PROGRESS_META_GAP + STATUS_LINE_H / 2.0;
                ui.painter().text(
                    egui::pos2(track.left(), meta_y),
                    egui::Align2::LEFT_CENTER,
                    i18n::format::download_progress_bytes(*received, *total),
                    ui_font::id(12.0),
                    pal.text_secondary,
                );
                ui.painter().text(
                    egui::pos2(track.right(), meta_y),
                    egui::Align2::RIGHT_CENTER,
                    format!("{pct}%"),
                    ui_font::id(12.0),
                    pal.text_secondary,
                );
            }
            let cancel_label = i18n::s().update_btn_cancel;
            draw_buttons(
                ui,
                actions_y,
                &[(cancel_label, BtnStyle::Soft, false, WindowAction::Cancel)],
                true,
            );
        }
        UpdatePhase::Verifying { .. } | UpdatePhase::Installing { .. } => {
            if let Some(state_rect) = layout.state {
                let text = if matches!(&phase, UpdatePhase::Verifying { .. }) {
                    i18n::s().update_status_verifying
                } else {
                    i18n::s().update_status_installing
                };
                ui.painter().text(
                    egui::pos2(body.center().x, state_rect.center().y),
                    egui::Align2::CENTER_CENTER,
                    text,
                    ui_font::id(13.0),
                    pal.text_secondary,
                );
            }
        }
        UpdatePhase::DownloadFailed { reason, .. } => {
            if let Some(state_rect) = layout.state {
                ui.painter().text(
                    egui::pos2(body.left(), state_rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    update::apply_error_text(*reason),
                    ui_font::id(12.0),
                    up.error_text,
                );
            }
            let skip_label = i18n::s().update_btn_skip;
            let later_label = i18n::s().update_btn_later;
            let retry_label = i18n::s().update_btn_retry;
            draw_buttons(
                ui,
                actions_y,
                &[
                    (
                        skip_label,
                        BtnStyle::Ghost,
                        true,
                        WindowAction::Skip(version.clone()),
                    ),
                    (retry_label, BtnStyle::Primary, false, WindowAction::Retry),
                    (later_label, BtnStyle::Soft, false, WindowAction::Later),
                ],
                true,
            );
        }
        UpdatePhase::Checking => {
            if let Some(state_rect) = layout.state {
                ui.painter().text(
                    egui::pos2(body.left(), state_rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    i18n::s().update_status_checking,
                    ui_font::id(12.0),
                    pal.text_secondary,
                );
            }
            let later_label = i18n::s().update_btn_later;
            draw_buttons(
                ui,
                actions_y,
                &[(later_label, BtnStyle::Soft, false, WindowAction::Later)],
                true,
            );
        }
        UpdatePhase::Failed => {
            if let Some(state_rect) = layout.state {
                ui.painter().text(
                    egui::pos2(body.left(), state_rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    i18n::s().update_status_failed,
                    ui_font::id(12.0),
                    up.error_text,
                );
            }
            let later_label = i18n::s().update_btn_later;
            let retry_label = i18n::s().update_btn_retry;
            draw_buttons(
                ui,
                actions_y,
                &[
                    (retry_label, BtnStyle::Primary, false, WindowAction::Recheck),
                    (later_label, BtnStyle::Soft, false, WindowAction::Later),
                ],
                true,
            );
        }
        UpdatePhase::Idle | UpdatePhase::UpToDate => {
            if let Some(state_rect) = layout.state {
                ui.painter().text(
                    egui::pos2(body.left(), state_rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    i18n::s().update_status_up_to_date,
                    ui_font::id(12.0),
                    pal.text_secondary,
                );
            }
            let later_label = i18n::s().update_btn_later;
            draw_buttons(
                ui,
                actions_y,
                &[(later_label, BtnStyle::Soft, false, WindowAction::Later)],
                true,
            );
        }
        UpdatePhase::Available { .. } => {
            if pending {
                // 资格判定尚未返回：三个按钮均禁用（设计 §4.2「待下载（资格判定中）」）。
                let skip_label = i18n::s().update_btn_skip;
                let later_label = i18n::s().update_btn_later;
                let install_label = i18n::s().update_btn_install;
                draw_buttons(
                    ui,
                    actions_y,
                    &[
                        (
                            skip_label,
                            BtnStyle::Ghost,
                            true,
                            WindowAction::Skip(version.clone()),
                        ),
                        (
                            install_label,
                            BtnStyle::Primary,
                            false,
                            WindowAction::Install,
                        ),
                        (later_label, BtnStyle::Soft, false, WindowAction::Later),
                    ],
                    false,
                );
            } else if blocked.is_some() {
                if let (Some(galley), Some(note_rect)) = (warn.as_ref(), layout.state) {
                    ui.painter()
                        .rect_filled(note_rect, egui::CornerRadius::same(7), up.warn_fill);
                    // 裁切到实测告示块高（galley 高 + 2×7 内边距），不用固定 48px。
                    let clip = egui::Rect::from_min_size(
                        note_rect.min,
                        egui::vec2(note_rect.width(), galley.size().y + WARN_PAD_Y * 2.0),
                    )
                    .intersect(note_rect);
                    ui.painter().with_clip_rect(clip).galley(
                        egui::pos2(note_rect.left() + WARN_PAD_X, note_rect.top() + WARN_PAD_Y),
                        galley.clone(),
                        up.warn_text,
                    );
                }
                let skip_label = i18n::s().update_btn_skip;
                let later_label = i18n::s().update_btn_later;
                let download_label = i18n::s().update_action_download;
                draw_buttons(
                    ui,
                    actions_y,
                    &[
                        (
                            skip_label,
                            BtnStyle::Ghost,
                            true,
                            WindowAction::Skip(version.clone()),
                        ),
                        (
                            download_label,
                            BtnStyle::Primary,
                            false,
                            WindowAction::OpenDownloadPage,
                        ),
                        (later_label, BtnStyle::Soft, false, WindowAction::Later),
                    ],
                    true,
                );
            } else if release.is_none() {
                // 旧清单：无安装包信息，只保留前往下载与稍后提醒
                let download_label = i18n::s().update_action_download;
                let later_label = i18n::s().update_btn_later;
                draw_buttons(
                    ui,
                    actions_y,
                    &[
                        (
                            download_label,
                            BtnStyle::Primary,
                            false,
                            WindowAction::OpenDownloadPage,
                        ),
                        (later_label, BtnStyle::Soft, false, WindowAction::Later),
                    ],
                    true,
                );
            } else {
                let skip_label = i18n::s().update_btn_skip;
                let later_label = i18n::s().update_btn_later;
                let install_label = i18n::s().update_btn_install;
                // 取消后旧 worker 尚在收尾（job_active）时禁用按钮，避免点击被
                // begin_download 的 job 守卫静默忽略。
                draw_buttons(
                    ui,
                    actions_y,
                    &[
                        (
                            skip_label,
                            BtnStyle::Ghost,
                            true,
                            WindowAction::Skip(version.clone()),
                        ),
                        (
                            install_label,
                            BtnStyle::Primary,
                            false,
                            WindowAction::Install,
                        ),
                        (later_label, BtnStyle::Soft, false, WindowAction::Later),
                    ],
                    !job_active,
                );
            }
        }
    }

    // 窗口内 1px 描边
    ui.painter().rect_stroke(
        ui.max_rect(),
        egui::CornerRadius::same(st::WINDOW_RADIUS),
        egui::Stroke::new(1.0, pal.window_stroke),
        egui::StrokeKind::Inside,
    );

    for action in actions {
        apply_action(shared, &ctx, action);
    }
}

fn apply_action(shared: &Arc<Mutex<Shared>>, ctx: &egui::Context, action: WindowAction) {
    match action {
        WindowAction::Install | WindowAction::Retry => spawn_update_download(shared, ctx),
        WindowAction::Recheck => spawn_update_check(shared, ctx),
        WindowAction::Cancel => {
            lock_shared(shared).update.cancel_download();
            ctx.request_repaint_of(viewport_id());
            ctx.request_repaint_of(egui::ViewportId::ROOT);
            ctx.request_repaint_of(crate::ui::settings::viewport_id());
        }
        WindowAction::Later => hide_window(shared, ctx),
        WindowAction::Skip(version) => {
            apply_skip_version(shared, ctx, &version);
            hide_window(shared, ctx);
        }
        WindowAction::OpenDownloadPage => {
            if let Err(err) = update::open_download_page() {
                log::warn!("打开下载页失败: {err}");
            }
        }
        WindowAction::OpenChangelog => {
            if let Err(err) = update::open_changelog() {
                log::warn!("打开更新日志失败: {err}");
            }
        }
    }
}

/// 隐藏后的公共收尾：Visible(false) + 缩窗定时器 + Dock 图标互查 + 根帧重绘。
/// 调用方负责先在共享态置 `window_open = false`（`hide_window` / `close_window` 已完成）。
fn finish_hide(ctx: &egui::Context) {
    ctx.send_viewport_cmd_to(viewport_id(), egui::ViewportCommand::Visible(false));
    platform::schedule_surface_shrink();
    // 本函数自身正在隐藏更新窗口，故只需互查另外两扇主窗口（根窗/设置窗）。
    if platform::root_visible() != Some(true) && platform::settings_visible() != Some(true) {
        platform::set_dock_icon(false);
    }
    ctx.request_repaint_of(egui::ViewportId::ROOT);
    ctx.request_repaint_of(crate::ui::settings::viewport_id());
}

/// 隐藏更新窗口（与设置窗 hide 同法）：置隐藏态后走公共收尾。
fn hide_window(shared: &Arc<Mutex<Shared>>, ctx: &egui::Context) {
    lock_shared(shared).update.hide_window();
    finish_hide(ctx);
    log::info!("更新窗口隐藏(open=false)");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body() -> egui::Rect {
        egui::Rect::from_min_max(
            egui::pos2(PAD_X, 48.0),
            egui::pos2(UPDATE_W - PAD_X, UPDATE_H - 20.0),
        )
    }

    /// 说明卡自然高度测量与真实渲染内容高度一致：测量偏小会让最后一行被
    /// ScrollArea 裁切（曾因版本行 `Ui::horizontal` 取 `interact_size.y` 高 20
    /// 而 `line_height(13)` 只算 15，短少 5pt 裁掉条目文字）。
    #[test]
    fn notes_measure_matches_rendered_content_height() {
        let ctx = egui::Context::default();
        crate::ui::install_ui_fonts(&ctx, true);
        use crate::update::manifest::{NoteItem, NoteTag, Notes};
        let newer = vec![
            update::Release {
                version: "2.9.0".into(),
                date: "2026-12-15".into(),
                size: 1,
                sha256: String::new(),
                url: String::new(),
                min_macos: None,
                notes: Notes {
                    zh: vec![
                    NoteItem {
                        tag: NoteTag::New,
                        text:
                            "应用内更新：发现新版本后在悬浮条与完整窗口提示，点击即可下载并安装。"
                                .into(),
                    },
                    NoteItem {
                        tag: NoteTag::Improve,
                        text: "优化磁盘读写性能。".into(),
                    },
                ],
                    en: vec![],
                },
            },
            update::Release {
                version: "2.8.4".into(),
                date: "2026-12-10".into(),
                size: 1,
                sha256: String::new(),
                url: String::new(),
                min_macos: None,
                notes: Notes {
                    zh: vec![NoteItem {
                        tag: NoteTag::Fix,
                        text: "修复高倍率字号下关于页版本行截断。".into(),
                    }],
                    en: vec![],
                },
            },
        ];
        let inner_w = (UPDATE_W - PAD_X * 2.0) - NOTES_PAD_X * 2.0;
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(UPDATE_W, UPDATE_H),
            )),
            ..Default::default()
        };
        let mut measured = 0.0;
        let mut content = 0.0;
        let pal = st::palette(false);
        let up = update_tokens::palette(false);
        let mut out = ctx.run_ui(raw, |ui| {
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(egui::Rect::from_min_size(
                        egui::pos2(0.0, 0.0),
                        egui::vec2(inner_w, 1000.0),
                    ))
                    .layout(egui::Layout::top_down(egui::Align::LEFT)),
            );
            child.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
            measured = measure_notes_height(&child, &newer, false, inner_w);
            let out = egui::ScrollArea::vertical()
                .id_salt("update-notes-test")
                .max_height(measured)
                .show(&mut child, |ui| {
                    draw_notes_content(ui, &newer, false, &pal, &up);
                });
            content = out.content_size.y;
        });
        out.textures_delta.clear();
        assert!(
            (content - measured).abs() <= 0.5,
            "measured={measured} content={content}"
        );
    }

    fn assert_no_overlap(layout: &VerticalLayout, body: egui::Rect) {
        let bottom_top = layout.state.map_or(layout.buttons_y, |r| r.top());
        assert!(
            layout.link.bottom() <= bottom_top,
            "链接行与底部区重叠: link.bottom={} bottom_top={bottom_top}",
            layout.link.bottom()
        );
        assert!(
            layout.link.top() >= body.top(),
            "链接行超出 body 顶边: {}",
            layout.link.top()
        );
        assert_eq!(layout.buttons_y + BUTTON_H, body.bottom());
        if let Some(notes) = layout.notes {
            assert!(
                notes.bottom() <= layout.link.top(),
                "说明卡与链接行重叠: notes.bottom={} link.top={}",
                notes.bottom(),
                layout.link.top()
            );
            assert!(notes.top() >= body.top(), "说明卡超出 body 顶边");
            assert!(notes.height() <= NOTES_MAX_H);
        }
        if let Some(state) = layout.state {
            assert!(
                state.bottom() <= layout.buttons_y - STATE_GAP,
                "状态块与按钮行重叠"
            );
            assert!(state.top() >= body.top(), "状态块超出 body 顶边");
        }
    }

    /// 六种状态代表高度（可用 / 告示公告 / 旧清单 / 下载 / 校验安装 / 失败）下
    /// 垂直布局无重叠、不越界；说明内容由短到长均成立。
    #[test]
    fn layout_has_no_overlap_across_states() {
        let body = body();
        for state_h in [0.0, 32.0, 18.0, 46.0, 120.0] {
            for notes in [None, Some(0.0), Some(40.0), Some(200.0), Some(5000.0)] {
                let l = layout_vertical(body, HEADER_H, notes, state_h);
                assert_no_overlap(&l, body);
            }
        }
    }

    /// 说明卡随内容自适应（短内容不留 260 空白），长内容 clamp 到剩余空间与上限。
    #[test]
    fn notes_card_is_adaptive_and_clamped() {
        let body = body();
        let short = layout_vertical(body, HEADER_H, Some(40.0), 0.0);
        let n = short.notes.unwrap();
        assert_eq!(n.height(), 40.0 + NOTES_PAD_Y * 2.0);
        assert!(n.height() < NOTES_MAX_H);

        let long = layout_vertical(body, HEADER_H, Some(5000.0), 0.0);
        let ln = long.notes.unwrap();
        assert!(ln.height() <= NOTES_MAX_H);
        assert!(ln.bottom() <= long.link.top());
        assert!(notes_inner_height(ln) > 0.0);

        // 告示块越高，说明卡可用高度越小；仍无重叠。
        let blocked = layout_vertical(body, HEADER_H, Some(5000.0), 120.0);
        let bn = blocked.notes.unwrap();
        assert!(bn.height() < ln.height());
        assert_no_overlap(&blocked, body);
    }

    /// 右侧按钮依调用顺序从右往左排，间距固定；左侧幽灵按钮外伸 body 左缘 6。
    #[test]
    fn button_row_places_right_buttons_right_to_left_and_ghost_left() {
        let body = body();
        let y = body.bottom() - BUTTON_H;
        let rects = button_rects(body, y, &[(88.0, true), (80.0, false), (60.0, false)]);
        assert_eq!(rects[0].left(), body.left() - GHOST_LEFT_INSET);
        assert_eq!(rects[0].width(), 88.0);
        assert_eq!(rects[1].right(), body.right());
        assert_eq!(rects[1].left(), body.right() - 80.0);
        assert_eq!(rects[2].right(), rects[1].left() - BUTTON_GAP);
        assert_eq!(rects[2].width(), 60.0);
        for r in &rects {
            assert_eq!(r.top(), y);
            assert_eq!(r.height(), BUTTON_H);
        }
        assert!(rects[0].right() < rects[2].left(), "幽灵按钮与右侧按钮重叠");
    }

    /// 禁用态：填充与文字减半且忽略 hover/pressed；启用态悬停变亮（钉住禁用分支）。
    #[test]
    fn disabled_button_dims_without_hover() {
        let pal = st::dark();
        let up = update_tokens::dark();
        let disabled = BtnState::disabled();
        assert!(!disabled.enabled);
        let primary_disabled = button_colors(BtnStyle::Primary, &pal, &up, disabled);
        assert_eq!(primary_disabled.0, up.accent.gamma_multiply(0.5));
        assert_eq!(primary_disabled.1, up.on_accent.gamma_multiply(0.5));
        let hovered_disabled = BtnState {
            enabled: false,
            hovered: true,
            pressed: true,
        };
        assert_eq!(
            button_colors(BtnStyle::Primary, &pal, &up, hovered_disabled),
            primary_disabled,
            "禁用态不得出现悬停/按下视觉"
        );
        let hovered = button_colors(BtnStyle::Primary, &pal, &up, BtnState::enabled(true, false));
        assert_eq!(hovered.0, up.accent_hover);
        assert_ne!(hovered, primary_disabled);

        let soft_disabled = button_colors(BtnStyle::Soft, &pal, &up, disabled);
        assert_eq!(
            soft_disabled,
            (
                pal.control_fill.gamma_multiply(0.5),
                pal.control_text.gamma_multiply(0.5)
            )
        );
        let ghost_disabled = button_colors(BtnStyle::Ghost, &pal, &up, hovered_disabled);
        assert_eq!(
            ghost_disabled,
            (
                egui::Color32::TRANSPARENT.gamma_multiply(0.5),
                up.ghost_text.gamma_multiply(0.5)
            )
        );
    }
}
