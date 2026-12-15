//! 更新窗口（deferred 视口，常驻注册，隐藏走 Visible(false)）。
//!
//! 宽 520 固定；44px 标题栏（原生交通灯浮于其上，标题居中，与设置窗同款）。
//! 窗口底/文本/卡片/控件取 `settings_tokens`，更新专属配色取 `update_tokens`。

use std::cell::RefCell;
use std::sync::{Arc, Mutex};

use eframe::egui;

use crate::i18n;
use crate::platform;
use crate::ui::font as ui_font;
use crate::ui::settings_tokens::{self as st, SettingsPalette};
use crate::ui::update_tokens::{self, UpdatePalette};
use crate::update::state::CloseResult;
use crate::update::{self, UpdatePhase};

use super::{apply_skip_version, lock_shared, spawn_update_download, Shared};

pub const UPDATE_W: f32 = 520.0;
pub const UPDATE_H: f32 = 500.0;
const PAD_X: f32 = 24.0;
const NOTES_MAX_H: f32 = 260.0;
const TRAFFIC_RESERVE: f32 = 80.0;
const BUTTON_H: f32 = 28.0;
const BUTTON_PAD_X: f32 = 12.0;
const BUTTON_GAP: f32 = 8.0;
/// 左侧幽灵按钮左缘相对 body 左缘的外伸量（按钮内再垫内边距，文字落在 body 内）。
const GHOST_LEFT_INSET: f32 = 6.0;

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
    Cancel,
    Later,
    Skip(String),
    OpenDownloadPage,
    OpenChangelog,
}

thread_local! {
    static ICON_TEX: RefCell<Option<(String, egui::TextureHandle)>> = const { RefCell::new(None) };
}

/// 取应用图标纹理（按 bundle 路径缓存；取不到返回 None，调用方画占位块）。
fn app_icon_texture(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    let bundle = platform::current_bundle_path()?;
    let key = bundle.to_string_lossy().into_owned();
    if let Some((cached_key, tex)) = ICON_TEX.with(|c| c.borrow().clone()) {
        if cached_key == key {
            return Some(tex);
        }
    }
    let rgba = platform::app_icon_rgba(&key)?;
    if rgba.len() != 64 * 64 * 4 {
        return None;
    }
    let image = egui::ColorImage::from_rgba_premultiplied([64, 64], &rgba);
    let tex = ctx.load_texture("update-app-icon", image, egui::TextureOptions::LINEAR);
    ICON_TEX.with(|c| *c.borrow_mut() = Some((key, tex.clone())));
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

/// 视口 pass：绘制窗口并在锁外落地动作。
pub fn draw(ui: &mut egui::Ui, shared: &Arc<Mutex<Shared>>) {
    let ctx = ui.ctx().clone();
    // 隐藏期不绘制（理由同设置/根视口：避免空 pass 重新长字形图集）。
    if platform::update_window_visible() == Some(false) {
        return;
    }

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
            CloseResult::Hide | CloseResult::Cancelled => {
                ctx.send_viewport_cmd_to(viewport_id(), egui::ViewportCommand::Visible(false));
                ctx.request_repaint_of(egui::ViewportId::ROOT);
            }
        }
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
    let drag_rect =
        egui::Rect::from_min_max(egui::pos2(bar.left() + TRAFFIC_RESERVE, bar.top()), bar.max);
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
    let (phase, release, eligibility, open) = {
        let s = lock_shared(shared);
        (
            s.update.phase().clone(),
            s.update.release().cloned(),
            s.update.eligibility().cloned(),
            s.update.window_open(),
        )
    };
    if !open {
        return;
    }

    let body = egui::Rect::from_min_max(
        egui::pos2(ui.max_rect().left() + PAD_X, bar.bottom() + 4.0),
        egui::pos2(ui.max_rect().right() - PAD_X, ui.max_rect().bottom() - 20.0),
    );
    let mut y = body.top();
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
    let icon_rect = egui::Rect::from_min_size(egui::pos2(body.left(), y), egui::vec2(56.0, 56.0));
    if let Some(tex) = app_icon_texture(&ctx) {
        ui.painter().image(
            tex.id(),
            icon_rect,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            egui::Color32::WHITE,
        );
    } else {
        ui.painter()
            .rect_filled(icon_rect, egui::CornerRadius::same(12), up.accent);
    }
    let title = i18n::format::update_available(&version);
    let meta = release
        .as_ref()
        .map(|r| i18n::format::release_meta(&r.target.date, r.target.size))
        .unwrap_or_default();
    ui.painter().text(
        egui::pos2(icon_rect.right() + 14.0, y + 18.0),
        egui::Align2::LEFT_CENTER,
        &title,
        ui_font::id(17.0),
        pal.text_primary,
    );
    ui.painter().text(
        egui::pos2(icon_rect.right() + 14.0, y + 38.0),
        egui::Align2::LEFT_CENTER,
        &meta,
        ui_font::id(12.0),
        pal.text_secondary,
    );
    y += 56.0 + 14.0;

    // 更新说明卡（高自适应，上限 260，超出滚动）
    let newer = release.as_ref().map(|r| r.newer.as_slice()).unwrap_or(&[]);
    if !newer.is_empty() {
        let card_rect = egui::Rect::from_min_size(
            egui::pos2(body.left(), y),
            egui::vec2(body.width(), NOTES_MAX_H),
        );
        ui.painter()
            .rect_filled(card_rect, egui::CornerRadius::same(10), pal.card_fill);
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(card_rect.shrink2(egui::vec2(16.0, 14.0)))
                .layout(egui::Layout::top_down(egui::Align::LEFT)),
        );
        child.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
        egui::ScrollArea::vertical()
            .id_salt("update-notes")
            .max_height(NOTES_MAX_H - 28.0)
            .show(&mut child, |ui| {
                for (gi, rel) in newer.iter().enumerate() {
                    if gi > 0 {
                        ui.add_space(8.0);
                        let r = ui.available_rect_before_wrap();
                        ui.painter().rect_filled(
                            egui::Rect::from_min_size(r.min, egui::vec2(r.width(), 1.0)),
                            egui::CornerRadius::ZERO,
                            pal.divider,
                        );
                        ui.add_space(9.0);
                    }
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(format!("v{}", rel.version))
                                .font(ui_font::id(13.0))
                                .color(pal.text_primary)
                                .strong(),
                        );
                        if !rel.date.is_empty() {
                            ui.label(
                                egui::RichText::new(&rel.date)
                                    .font(ui_font::id(11.5))
                                    .color(pal.text_secondary),
                            );
                        }
                    });
                    ui.add_space(4.0);
                    let items = rel.notes.for_lang(matches!(i18n::lang(), i18n::Lang::En));
                    for item in items {
                        ui.horizontal(|ui| {
                            if let Some(tag) = update::note_tag_text(item.tag) {
                                let (bg, fg) = match item.tag {
                                    update::NoteTag::New => (up.tag_new_fill, up.tag_new_text),
                                    update::NoteTag::Improve => {
                                        (up.tag_improve_fill, up.tag_improve_text)
                                    }
                                    update::NoteTag::Fix => (up.tag_fix_fill, up.tag_fix_text),
                                    update::NoteTag::Other => (up.tag_fix_fill, up.tag_fix_text),
                                };
                                egui::Frame::NONE
                                    .fill(bg)
                                    .corner_radius(egui::CornerRadius::same(5))
                                    .inner_margin(egui::Margin::symmetric(6, 1))
                                    .show(ui, |ui| {
                                        ui.label(
                                            egui::RichText::new(tag)
                                                .font(ui_font::id(11.0))
                                                .color(fg),
                                        );
                                    });
                                ui.add_space(2.0);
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
                        ui.add_space(4.0);
                    }
                }
            });
        y += NOTES_MAX_H + 12.0;
    }

    // 链接行
    let link_label = i18n::s().update_link_changelog;
    let link_w = text_width(ui, link_label, 12.0) + 14.0;
    let link_rect = egui::Rect::from_min_size(egui::pos2(body.left(), y), egui::vec2(link_w, 18.0));
    let link = ui.interact(
        link_rect,
        ui.scope_id().with("update-changelog"),
        egui::Sense::click(),
    );
    let link_color = if link.hovered() {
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
    if link.clicked() {
        actions.push(WindowAction::OpenChangelog);
    }

    // 状态区 + 按钮区（底部对齐）
    let actions_y = body.bottom() - BUTTON_H;
    let mut draw_buttons = |ui: &mut egui::Ui,
                            y_buttons: f32,
                            defs: &[(&str, BtnStyle, bool, WindowAction)],
                            enabled: bool| {
        let mut x_right = body.right();
        for (label, style, left, action) in defs {
            let w = text_width(ui, label, 13.0) + BUTTON_PAD_X * 2.0;
            let rect = place_button(body, y_buttons, w, *left, &mut x_right);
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
            // 进度条（高 6）+ 文案行 + 取消
            let ratio = if *total > 0 {
                (*received as f32 / *total as f32).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let track = egui::Rect::from_min_size(
                egui::pos2(body.left(), actions_y - 42.0),
                egui::vec2(body.width(), 6.0),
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
            ui.painter().text(
                egui::pos2(track.left(), track.bottom() + 12.0),
                egui::Align2::LEFT_CENTER,
                i18n::format::download_progress_bytes(*received, *total),
                ui_font::id(12.0),
                pal.text_secondary,
            );
            ui.painter().text(
                egui::pos2(track.right(), track.bottom() + 12.0),
                egui::Align2::RIGHT_CENTER,
                format!("{pct}%"),
                ui_font::id(12.0),
                pal.text_secondary,
            );
            let cancel_label = i18n::s().update_btn_cancel;
            draw_buttons(
                ui,
                actions_y,
                &[(cancel_label, BtnStyle::Soft, false, WindowAction::Cancel)],
                true,
            );
        }
        UpdatePhase::Verifying { .. } | UpdatePhase::Installing { .. } => {
            let text = if matches!(phase, UpdatePhase::Verifying { .. }) {
                i18n::s().update_status_verifying
            } else {
                i18n::s().update_status_installing
            };
            ui.painter().text(
                egui::pos2(body.center().x, actions_y + BUTTON_H / 2.0),
                egui::Align2::CENTER_CENTER,
                text,
                ui_font::id(13.0),
                pal.text_secondary,
            );
        }
        UpdatePhase::DownloadFailed { reason, .. } => {
            ui.painter().text(
                egui::pos2(body.left(), actions_y - 18.0),
                egui::Align2::LEFT_CENTER,
                update::apply_error_text(*reason),
                ui_font::id(12.0),
                up.error_text,
            );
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
        _ => {
            // Available / 其他：按安装资格决定主动作
            let blocked = match &eligibility {
                Some(Err(block)) => Some(*block),
                _ => None,
            };
            let pending = eligibility.is_none() && release.is_some();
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
            } else if let Some(block) = blocked {
                let notice = update::install_block_text(block);
                let note_rect = egui::Rect::from_min_max(
                    egui::pos2(body.left(), actions_y - 56.0),
                    egui::pos2(body.right(), actions_y - 8.0),
                );
                ui.painter()
                    .rect_filled(note_rect, egui::CornerRadius::same(7), up.warn_fill);
                let wrap_w = note_rect.width() - 20.0;
                let galley =
                    ui.painter()
                        .layout(notice.to_owned(), ui_font::id(12.0), up.warn_text, wrap_w);
                ui.painter().with_clip_rect(note_rect).galley(
                    egui::pos2(note_rect.left() + 10.0, note_rect.top() + 7.0),
                    galley,
                    up.warn_text,
                );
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
                    true,
                );
            }
        }
    }

    // 窗口内 1px 描边
    ui.painter().rect_stroke(
        ui.max_rect(),
        egui::CornerRadius::same(12),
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
        WindowAction::Cancel => {
            lock_shared(shared).update.cancel_download();
            ctx.request_repaint_of(viewport_id());
            ctx.request_repaint_of(egui::ViewportId::ROOT);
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

fn hide_window(shared: &Arc<Mutex<Shared>>, ctx: &egui::Context) {
    lock_shared(shared).update.hide_window();
    ctx.send_viewport_cmd_to(viewport_id(), egui::ViewportCommand::Visible(false));
    ctx.request_repaint_of(egui::ViewportId::ROOT);
}
