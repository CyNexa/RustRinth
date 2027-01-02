//! Bespoke Modrinth-style UI component kit built on `egui` primitives.
//!
//! All buttons, pills, toggles, search bars, rounded icons, shimmer skeletons,
//! floating modals, and CommonMark-lite descriptions live here so no screen
//! falls back to generic default ImGui styling.

use std::f32::consts::{PI, TAU};

use egui::epaint::Shadow;
use egui::{
    Align, Align2, Color32, CornerRadius, CursorIcon, FontFamily, FontId, Frame, Id, Image,
    Layout, Margin, Modal, Rect, Response, RichText, Sense, Shape, Stroke, StrokeKind, TextEdit,
    TextureHandle, Ui, pos2, vec2,
};

use crate::ui::helpers::{strip_html_tags, strip_inline_markdown};
use crate::ui::icons::{self, IconKind};
use crate::ui::theme::{self, Palette};

/// Large page heading.
pub fn page_heading(text: &str, p: &Palette) -> RichText {
    RichText::new(text)
        .font(FontId::new(29.0, theme::semibold_family()))
        .color(p.text_primary)
}

/// Section heading (`16px` semibold/bold).
pub fn section_heading(text: &str, p: &Palette) -> RichText {
    RichText::new(text)
        .font(FontId::new(17.0, theme::semibold_family()))
        .color(p.text_primary)
}

/// Card title (`14.5px` semibold/bold).
pub fn semibold_text(text: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(text.into())
        .font(FontId::new(size, theme::semibold_family()))
        .color(color)
}

/// Muted helper text (`12px` regular).
pub fn muted_text(text: impl Into<String>, size: f32, p: &Palette) -> RichText {
    RichText::new(text.into()).size(size).color(p.text_muted)
}

pub const CARD_BORDER_WIDTH: f32 = 1.5;
pub const ACTION_HEIGHT: f32 = 38.0;
pub const SEARCH_HEIGHT: f32 = 42.0;

/// Standard rounded card frame.
pub fn card_frame(p: &Palette, elevated: bool) -> Frame {
    Frame::new()
        .fill(if elevated { p.bg_elevated } else { p.bg_card })
        .stroke(Stroke::new(
            CARD_BORDER_WIDTH,
            if elevated {
                p.border_strong
            } else {
                p.border_subtle
            },
        ))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(14))
}

/// Emerald-highlighted card frame for active accounts or running instances.
pub fn accent_card_frame(p: &Palette, accent: Color32) -> Frame {
    Frame::new()
        .fill(Palette::blend(p.bg_card, accent, 0.08))
        .stroke(Stroke::new(1.5, Palette::tint(accent, 175)))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(14))
}

/// Renders a soft borderless pill badge.
pub fn badge(ui: &mut Ui, label: impl Into<String>, color: Color32) -> Response {
    let text = label.into();
    let font = FontId::new(11.0, theme::semibold_family());
    let galley = ui.painter().layout_no_wrap(text, font, color);
    let desired = vec2(galley.size().x + 14.0, 20.0);
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::hover());
    if ui.is_rect_visible(rect) {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(10), Palette::tint(color, 36));
        let pos = pos2(
            rect.center().x - galley.size().x * 0.5,
            rect.center().y - galley.size().y * 0.5,
        );
        ui.painter().galley(pos, galley, color);
    }
    resp
}

/// Renders a small dot + label status badge.
pub fn status_pill(ui: &mut Ui, label: &str, color: Color32) -> Response {
    let font = FontId::new(11.0, theme::semibold_family());
    let galley = ui.painter().layout_no_wrap(label.to_owned(), font, color);
    let desired = vec2(galley.size().x + 24.0, 21.0);
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::hover());
    if ui.is_rect_visible(rect) {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(11), Palette::tint(color, 34));
        ui.painter()
            .circle_filled(pos2(rect.left() + 10.0, rect.center().y), 3.0, color);
        let pos = pos2(
            rect.left() + 17.0,
            rect.center().y - galley.size().y * 0.5,
        );
        ui.painter().galley(pos, galley, color);
    }
    resp
}

#[derive(Clone, Copy)]
pub enum BtnVariant {
    Primary,
    Secondary,
    Danger,
}

/// Smooth animated Modrinth button with optional leading icon.
#[allow(clippy::too_many_arguments)]
pub fn styled_btn(
    ui: &mut Ui,
    label: &str,
    icon: Option<IconKind>,
    variant: BtnVariant,
    enabled: bool,
    min_width: f32,
    height: f32,
    p: &Palette,
    has_icons: bool,
) -> Response {
    let font = FontId::new(14.5, theme::semibold_family());
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, p.text_primary);
    let icon_w = if icon.is_some() { 20.0 } else { 0.0 };
    let pad_x = if label.is_empty() { 10.0 } else { 14.0 };
    let w = (galley.size().x + icon_w + pad_x * 2.0).max(min_width);
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(vec2(w, height), sense);
    if enabled && resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let hover_t = ui.ctx().animate_bool_responsive(resp.id, enabled && resp.hovered());

    if ui.is_rect_visible(rect) {
        let (fill, border, fg) = match variant {
            BtnVariant::Primary => {
                if !enabled {
                    (
                        Palette::tint(p.accent, 65),
                        Color32::TRANSPARENT,
                        Palette::tint(p.text_muted, 180),
                    )
                } else if resp.is_pointer_button_down_on() {
                    (p.accent_pressed, Color32::TRANSPARENT, p.accent_contrast)
                } else {
                    (
                        Palette::blend(p.accent, p.accent_hover, hover_t),
                        Color32::TRANSPARENT,
                        p.accent_contrast,
                    )
                }
            }
            BtnVariant::Secondary => {
                if !enabled {
                    (p.bg_card, p.border_subtle, p.text_muted)
                } else if resp.is_pointer_button_down_on() {
                    (p.bg_input, p.border_strong, p.text_primary)
                } else {
                    (
                        Palette::blend(p.bg_elevated, p.bg_card_hover, hover_t * 0.8),
                        Palette::blend(p.border_subtle, p.border_strong, hover_t),
                        p.text_primary,
                    )
                }
            }
            BtnVariant::Danger => {
                if !enabled {
                    (
                        Palette::tint(p.danger, 22),
                        Palette::tint(p.danger, 50),
                        p.text_muted,
                    )
                } else if resp.is_pointer_button_down_on() {
                    (Palette::blend(p.danger, Color32::BLACK, 0.2), p.danger, Color32::WHITE)
                } else if hover_t > 0.05 {
                    (
                        Palette::blend(Palette::tint(p.danger, 36), p.danger, hover_t),
                        Palette::blend(Palette::tint(p.danger, 95), p.danger, hover_t),
                        Palette::blend(p.danger_hover, Color32::WHITE, hover_t),
                    )
                } else {
                    (
                        Palette::tint(p.danger, 34),
                        Palette::tint(p.danger, 90),
                        p.danger_hover,
                    )
                }
            }
        };

        ui.painter()
            .rect_filled(rect, CornerRadius::same(10), fill);
        if border != Color32::TRANSPARENT {
            ui.painter()
                .rect_stroke(rect, CornerRadius::same(10), Stroke::new(1.0, border), StrokeKind::Inside);
        }

        let content_w = galley.size().x + if icon.is_some() { 20.0 } else { 0.0 };
        let mut x = rect.center().x - content_w * 0.5;
        if let Some(kind) = icon {
            let icon_rect = Rect::from_center_size(pos2(x + 7.0, rect.center().y), vec2(14.0, 14.0));
            icons::paint_icon(ui.painter(), icon_rect, kind, fg, has_icons);
            x += 20.0;
        }
        if !label.is_empty() {
            let pos = pos2(x, rect.center().y - galley.size().y * 0.5);
            ui.painter().galley_with_override_text_color(pos, galley, fg);
        }
        if enabled && resp.has_focus() {
            ui.painter().rect_stroke(rect.expand(2.0), 12, Stroke::new(1.5, p.text_primary), StrokeKind::Outside);
        }
    }

    resp
}

pub fn primary_btn(
    ui: &mut Ui,
    label: &str,
    icon: Option<IconKind>,
    enabled: bool,
    p: &Palette,
    has_icons: bool,
) -> Response {
    styled_btn(ui, label, icon, BtnVariant::Primary, enabled, 0.0, ACTION_HEIGHT, p, has_icons)
}

pub fn secondary_btn(
    ui: &mut Ui,
    label: &str,
    icon: Option<IconKind>,
    enabled: bool,
    p: &Palette,
    has_icons: bool,
) -> Response {
    styled_btn(ui, label, icon, BtnVariant::Secondary, enabled, 0.0, ACTION_HEIGHT, p, has_icons)
}

pub fn danger_btn(
    ui: &mut Ui,
    label: &str,
    icon: Option<IconKind>,
    enabled: bool,
    p: &Palette,
    has_icons: bool,
) -> Response {
    styled_btn(ui, label, icon, BtnVariant::Danger, enabled, 0.0, ACTION_HEIGHT, p, has_icons)
}

/// Compact square icon-only button with tooltip.
#[allow(clippy::too_many_arguments)]
pub fn icon_btn(
    ui: &mut Ui,
    icon: IconKind,
    size: f32,
    danger: bool,
    enabled: bool,
    tooltip: &str,
    p: &Palette,
    has_icons: bool,
) -> Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(vec2(size, size), sense);
    if enabled && resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let hover_t = ui.ctx().animate_bool_responsive(resp.id, enabled && resp.hovered());
    if ui.is_rect_visible(rect) {
        let (bg, fg) = if !enabled {
            (Palette::tint(p.bg_elevated, 110), Palette::tint(p.text_muted, 110))
        } else if danger {
            (
                Palette::blend(Palette::tint(p.danger, 28), p.danger, hover_t * 0.85),
                Palette::blend(p.danger_hover, Color32::WHITE, hover_t),
            )
        } else {
            (
                Palette::blend(p.bg_elevated, p.bg_card_hover, hover_t),
                Palette::blend(p.text_secondary, p.text_primary, hover_t),
            )
        };
        ui.painter()
            .rect_filled(rect, CornerRadius::same(8), bg);
        let icon_rect = Rect::from_center_size(rect.center(), vec2(size * 0.50, size * 0.50));
        icons::paint_icon(ui.painter(), icon_rect, icon, fg, has_icons);
        if enabled && resp.has_focus() {
            ui.painter().rect_stroke(rect, 8, Stroke::new(1.5, p.accent), StrokeKind::Inside);
        }
    }
    if !tooltip.is_empty() {
        resp.on_hover_text(tooltip)
    } else {
        resp
    }
}

/// Circular Modrinth Play / Stop / Launching action button with animated spinner.
pub fn circle_play_stop_btn(
    ui: &mut Ui,
    size: f32,
    running: bool,
    launching: bool,
    p: &Palette,
    has_icons: bool,
) -> Response {
    let sense = if launching && !running {
        Sense::hover()
    } else {
        Sense::click()
    };
    let (rect, resp) = ui.allocate_exact_size(vec2(size, size), sense);
    if (!launching || running) && resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let hover_t = ui
        .ctx()
        .animate_bool_responsive(resp.id, (!launching || running) && resp.hovered());

    if ui.is_rect_visible(rect) {
        let radius = size * 0.5;
        if running {
            let bg = Palette::blend(p.danger, p.danger_hover, hover_t);
            ui.painter().circle_filled(rect.center(), radius, bg);
            let icon_rect = Rect::from_center_size(rect.center(), vec2(size * 0.42, size * 0.42));
            icons::paint_icon(ui.painter(), icon_rect, IconKind::Stop, Color32::WHITE, has_icons);
        } else if launching {
            ui.painter()
                .circle_filled(rect.center(), radius, Palette::tint(p.accent, 42));
            let t = ui.input(|i| i.time) as f32;
            paint_spinner(ui.painter(), rect.center(), radius * 0.52, t, p.accent);
        } else {
            let bg = if resp.is_pointer_button_down_on() {
                p.accent_pressed
            } else {
                Palette::blend(p.accent, p.accent_hover, hover_t)
            };
            ui.painter().circle_filled(rect.center(), radius, bg);
            let icon_rect = Rect::from_center_size(
                rect.center() + vec2(size * 0.025, 0.0),
                vec2(size * 0.44, size * 0.44),
            );
            icons::paint_icon(
                ui.painter(),
                icon_rect,
                IconKind::Play,
                p.accent_contrast,
                has_icons,
            );
        }
    }
    resp
}

/// Smooth rotating arc spinner used inside launching buttons and loading rows.
pub fn paint_spinner(painter: &egui::Painter, center: egui::Pos2, radius: f32, time: f32, color: Color32) {
    let segments = 14;
    let start = time * 4.2;
    let span = PI * 1.35;
    let mut pts = Vec::with_capacity(segments + 1);
    for i in 0..=segments {
        let a = start + (i as f32 / segments as f32) * span;
        pts.push(pos2(center.x + a.cos() * radius, center.y + a.sin() * radius));
    }
    painter.add(Shape::line(pts, Stroke::new(2.2, color)));
}

/// Pill-shaped tab button for primary sub-navigation bars.
pub fn pill_tab(ui: &mut Ui, label: &str, active: bool, p: &Palette) -> Response {
    let font = FontId::new(13.0, theme::semibold_family());
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, p.text_primary);
    let desired = vec2(galley.size().x + 28.0, 35.0);
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let hover_t = ui.ctx().animate_bool_responsive(resp.id, resp.hovered());
    if ui.is_rect_visible(rect) {
        let (fill, fg) = if active {
            (Palette::tint(p.accent, 42), p.accent)
        } else {
            (
                Palette::tint(Color32::WHITE, (hover_t * 16.0) as u8),
                Palette::blend(p.text_secondary, p.text_primary, hover_t),
            )
        };
        ui.painter()
            .rect_filled(rect, CornerRadius::same(16), fill);
        if active {
            ui.painter().rect_stroke(
                rect,
                CornerRadius::same(16),
                Stroke::new(1.0, Palette::tint(p.accent, 90)),
                StrokeKind::Inside,
            );
        }
        let pos = pos2(
            rect.center().x - galley.size().x * 0.5,
            rect.center().y - galley.size().y * 0.5,
        );
        ui.painter().galley(pos, galley, fg);
    }
    resp
}

/// Compact pill filter chip for loaders, categories, and log levels.
pub fn filter_chip(ui: &mut Ui, label: &str, active: bool, color: Color32, p: &Palette) -> Response {
    let font = FontId::new(13.0, theme::semibold_family());
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, p.text_primary);
    let desired = vec2(galley.size().x + 22.0, 30.0);
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let hover_t = ui.ctx().animate_bool_responsive(resp.id, resp.hovered());
    if ui.is_rect_visible(rect) {
        let (fill, border, fg) = if active {
            (
                Palette::tint(color, 44),
                Palette::tint(color, 130),
                color,
            )
        } else {
            (
                Palette::blend(p.bg_card, p.bg_card_hover, hover_t),
                Palette::blend(p.border_subtle, p.border_strong, hover_t),
                Palette::blend(p.text_secondary, p.text_primary, hover_t),
            )
        };
        ui.painter()
            .rect_filled(rect, CornerRadius::same(13), fill);
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(13),
            Stroke::new(1.0, border),
            StrokeKind::Inside,
        );
        let pos = pos2(
            rect.center().x - galley.size().x * 0.5,
            rect.center().y - galley.size().y * 0.5,
        );
        ui.painter().galley(pos, galley, fg);
    }
    resp
}

/// Sliding iOS/Modrinth-style pill toggle switch (`36x20`).
pub fn toggle_switch(ui: &mut Ui, on: &mut bool, p: &Palette) -> Response {
    let desired = vec2(36.0, 20.0);
    let (rect, mut resp) = ui.allocate_exact_size(desired, Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = ui.ctx().animate_bool_responsive(resp.id, *on);
    if ui.is_rect_visible(rect) {
        let bg = Palette::blend(p.bg_elevated, p.accent, t);
        let border = Palette::blend(p.border_strong, p.accent, t);
        ui.painter()
            .rect_filled(rect, CornerRadius::same(10), bg);
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(10),
            Stroke::new(1.0, border),
            StrokeKind::Inside,
        );
        let knob_x = egui::lerp((rect.left() + 10.0)..=(rect.right() - 10.0), t);
        let knob_color = Palette::blend(p.text_primary, p.accent_contrast, t * 0.9);
        ui.painter()
            .circle_filled(pos2(knob_x, rect.center().y), 7.0, knob_color);
    }
    resp
}

/// Sleek search input bar with leading magnifying glass and trailing clear button.
pub fn search_bar(
    ui: &mut Ui,
    query: &mut String,
    placeholder: &str,
    width: f32,
    p: &Palette,
    has_icons: bool,
) -> (Response, bool) {
    let mut submitted = false;
    let height = SEARCH_HEIGHT - 2.0;
    let frame_resp = Frame::new()
        .fill(p.bg_input)
        .stroke(Stroke::new(1.0, p.border_subtle))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(10, 0))
        .show(ui, |ui| {
            let inner_w = (width - 22.0).max(80.0);
            ui.allocate_ui_with_layout(
                vec2(inner_w, height),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 7.0;
                    icons::icon_widget(ui, IconKind::Search, 17.0, p.text_muted, has_icons);
                    let clear_w = if query.is_empty() { 0.0 } else { 33.0 };
                    let text_w = (ui.available_width() - clear_w).max(40.0);
                    let te = ui.add_sized(
                        vec2(text_w, height - 4.0),
                        TextEdit::singleline(query)
                            .font(FontId::proportional(15.0))
                            .align(Align2::LEFT_CENTER)
                            .hint_text(RichText::new(placeholder).color(p.text_muted))
                            .frame(Frame::NONE)
                            .margin(Margin::ZERO),
                    );
                    if te.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        submitted = true;
                    }
                    if !query.is_empty()
                        && icon_btn(ui, IconKind::Close, 26.0, false, true, "Clear", p, has_icons)
                            .clicked()
                    {
                        query.clear();
                        submitted = true;
                    }
                    te
                },
            )
            .inner
        });

    let te = frame_resp.inner;
    if te.has_focus() {
        ui.painter().rect_stroke(
            frame_resp.response.rect,
            CornerRadius::same(10),
            Stroke::new(1.5, p.accent),
            StrokeKind::Inside,
        );
    }
    (te, submitted)
}

/// Rounded image with a pictogram when artwork is unavailable.
pub fn rounded_icon(
    ui: &mut Ui,
    texture: Option<&TextureHandle>,
    fallback: IconKind,
    accent: Color32,
    size: f32,
    radius: u8,
) {
    if let Some(tex) = texture {
        let img = Image::from_texture((tex.id(), vec2(size, size)))
            .corner_radius(CornerRadius::same(radius));
        ui.add(img);
    } else {
        let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
        if ui.is_rect_visible(rect) {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(radius), Palette::tint(accent, 38));
            icons::paint_icon(
                ui.painter(),
                Rect::from_center_size(rect.center(), rect.size() * 0.55),
                fallback,
                accent,
                false,
            );
        }
    }
}

/// Allocates a square instance tile for the library and instance pages.
pub fn instance_icon(
    ui: &mut Ui,
    texture: Option<&TextureHandle>,
    instance_id: &str,
    size: f32,
    radius: u8,
) {
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    icons::paint_instance_icon(ui, rect, texture, instance_id, radius);
}

/// Animated skeleton shimmer placeholder box (only repaints when parent requests frames).
pub fn shimmer_box(ui: &mut Ui, size: egui::Vec2, radius: u8, phase: f32, p: &Palette) {
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    if ui.is_rect_visible(rect) {
        let wave = 0.5 + 0.5 * ((phase * TAU).sin());
        let color = Palette::blend(p.bg_card_hover, p.bg_elevated, wave);
        ui.painter()
            .rect_filled(rect, CornerRadius::same(radius), color);
    }
}

/// Horizontal subtle divider line.
pub fn h_divider(ui: &mut Ui, p: &Palette) {
    let w = ui.available_width().max(1.0);
    let (rect, _) = ui.allocate_exact_size(vec2(w, 1.0), Sense::hover());
    if ui.is_rect_visible(rect) {
        ui.painter().rect_filled(rect, CornerRadius::ZERO, p.border_subtle);
    }
}

/// Floating centered modal overlay with dimmed backdrop and Escape / close button handling.
#[allow(clippy::too_many_arguments)]
pub fn modal_dialog<R>(
    ctx: &egui::Context,
    id_str: &'static str,
    title: &str,
    width: f32,
    p: &Palette,
    has_icons: bool,
    open: &mut bool,
    content: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    if !*open {
        return None;
    }

    let frame = Frame::new()
        .fill(p.bg_elevated)
        .stroke(Stroke::new(1.0, p.border_strong))
        .corner_radius(CornerRadius::same(16))
        .inner_margin(Margin::same(20))
        .shadow(Shadow {
            offset: [0, 14],
            blur: 36,
            spread: 0,
            color: Color32::from_black_alpha(175),
        });

    let mut close_clicked = false;
    let modal_resp = Modal::new(Id::unique(id_str))
        .backdrop_color(Color32::from_black_alpha(168))
        .frame(frame)
        .show(ctx, |ui| {
            ui.set_width(width);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(title)
                        .font(FontId::new(18.0, theme::semibold_family()))
                        .color(p.text_primary),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icon_btn(ui, IconKind::Close, 28.0, false, true, "Close", p, has_icons)
                        .clicked()
                    {
                        close_clicked = true;
                    }
                });
            });
            ui.add_space(10.0);
            content(ui)
        });

    if close_clicked || modal_resp.should_close() {
        *open = false;
    }
    Some(modal_resp.inner)
}

/// Clean CommonMark-lite Markdown renderer for Project Detail descriptions.
pub fn render_markdown(ui: &mut Ui, markdown: &str, p: &Palette) {
    let cleaned = strip_html_tags(markdown);
    let mut in_code_block = false;
    let mut code_buf = String::new();

    for raw in cleaned.lines() {
        let trimmed = raw.trim_end();
        if trimmed.trim_start().starts_with("```") {
            if in_code_block {
                Frame::new()
                    .fill(p.bg_terminal)
                    .stroke(Stroke::new(1.0, p.border_subtle))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::same(10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            RichText::new(code_buf.trim_end())
                                .font(FontId::new(12.0, FontFamily::Monospace))
                                .color(p.text_secondary),
                        );
                    });
                ui.add_space(4.0);
                code_buf.clear();
                in_code_block = false;
            } else {
                in_code_block = true;
            }
            continue;
        }

        if in_code_block {
            code_buf.push_str(raw);
            code_buf.push('\n');
            continue;
        }

        let line = trimmed.trim();
        if line.is_empty() {
            ui.add_space(5.0);
            continue;
        }

        if line.len() >= 3
            && (line.chars().all(|c| c == '-' || c == ' ')
                || line.chars().all(|c| c == '*' || c == ' '))
        {
            ui.add_space(4.0);
            h_divider(ui, p);
            ui.add_space(4.0);
            continue;
        }

        if let Some(rest) = line.strip_prefix("### ") {
            ui.add_space(4.0);
            ui.label(semibold_text(strip_inline_markdown(rest), 14.5, p.text_primary));
        } else if let Some(rest) = line.strip_prefix("## ") {
            ui.add_space(6.0);
            ui.label(semibold_text(strip_inline_markdown(rest), 16.5, p.text_primary));
        } else if let Some(rest) = line.strip_prefix("# ") {
            ui.add_space(8.0);
            ui.label(semibold_text(strip_inline_markdown(rest), 19.0, p.text_primary));
            h_divider(ui, p);
        } else if let Some(rest) = line.strip_prefix("> ") {
            Frame::new()
                .fill(Palette::tint(p.accent, 14))
                .stroke(Stroke::new(1.0, Palette::tint(p.accent, 45)))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(strip_inline_markdown(rest))
                            .size(13.0)
                            .color(p.text_secondary),
                    );
                });
        } else if let Some(rest) = line
            .strip_prefix("- ")
            .or_else(|| line.strip_prefix("* "))
            .or_else(|| line.strip_prefix("+ "))
        {
            ui.horizontal_wrapped(|ui| {
                ui.add_space(8.0);
                ui.label(RichText::new("•").color(p.accent).size(13.0));
                ui.label(
                    RichText::new(strip_inline_markdown(rest))
                        .size(13.0)
                        .color(p.text_secondary),
                );
            });
        } else {
            let text = strip_inline_markdown(line);
            if !text.is_empty() {
                ui.label(RichText::new(text).size(13.0).color(p.text_secondary));
            }
        }
    }

    if in_code_block && !code_buf.is_empty() {
        ui.label(
            RichText::new(code_buf.trim_end())
                .font(FontId::new(12.0, FontFamily::Monospace))
                .color(p.text_secondary),
        );
    }
}

/// Interactive label styled as a subtle clickable link with pointing hand cursor.
pub fn link_label(ui: &mut Ui, text: &str, color: Color32, size: f32) -> Response {
    let resp = ui.add(
        egui::Label::new(
            RichText::new(text)
                .font(FontId::new(size, theme::semibold_family()))
                .color(color),
        )
        .sense(Sense::click())
        .truncate(),
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp
}
