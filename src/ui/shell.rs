//! Desktop shell chrome: title bar, navigation rail, right sidebar,
//! floating Create & Delete modals, and bottom-right toast overlay.

use std::collections::HashMap;

use egui::epaint::Shadow;
use egui::{
    Align, Align2, Area, Color32, CornerRadius, CursorIcon, FontId, Frame, Id, Layout, Margin,
    Order, Rect, RichText, ScrollArea, Sense, Stroke, StrokeKind, TextEdit, TextureHandle, Ui,
    pos2, vec2,
};

use crate::db::Instance;
use crate::ui::components;
use crate::ui::icons::{self, IconKind};
use crate::ui::instances::InstancesState;
use crate::ui::theme::{self, Palette};
use crate::ui::types::{LoaderChoice, Tab, UiAction};

/// Paints a vertically centered single-line label allocated to `bar_h` so every
/// top-bar text item shares the exact same geometric midline as icons and buttons.
fn top_bar_label(
    ui: &mut Ui,
    text: &str,
    font: FontId,
    color: Color32,
    height: f32,
    clickable: bool,
) -> egui::Response {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping {
        max_width: (ui.available_width() - 2.0).max(0.0),
        max_rows: 1,
        break_anywhere: true,
        ..Default::default()
    };
    let galley = ui.painter().layout_job(job);
    let sense = if clickable {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(vec2(galley.size().x + 2.0, height), sense);
    if clickable && resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let draw_color = if clickable && resp.hovered() {
        Color32::WHITE
    } else {
        color
    };
    let pos = pos2(rect.left(), rect.center().y - galley.size().y * 0.5);
    let elided = galley.elided;
    ui.painter()
        .galley_with_override_text_color(pos, galley, draw_color);
    if elided {
        resp.on_hover_text(text)
    } else {
        resp
    }
}

/// Minimal ghost icon button for the top bar (transparent at rest, soft highlight on hover).
#[allow(clippy::too_many_arguments)]
fn top_bar_icon_btn(
    ui: &mut Ui,
    icon: IconKind,
    size: f32,
    active: bool,
    enabled: bool,
    tooltip: &str,
    p: &Palette,
    has_icons: bool,
) -> egui::Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(vec2(size, size), sense);
    if enabled && resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let ht = ui
        .ctx()
        .animate_bool_responsive(resp.id, enabled && resp.hovered());
    if active || ht > 0.01 {
        let bg = if active {
            Palette::tint(p.accent, 28)
        } else {
            Palette::tint(Color32::WHITE, (ht * 20.0) as u8)
        };
        ui.painter().rect_filled(rect, CornerRadius::same(7), bg);
    }
    let fg = if !enabled {
        Palette::tint(p.text_muted, 95)
    } else if active {
        p.accent
    } else {
        Palette::blend(p.text_secondary, p.text_primary, ht)
    };
    icons::paint_icon(
        ui.painter(),
        Rect::from_center_size(rect.center(), vec2(16.0, 16.0)),
        icon,
        fg,
        has_icons,
    );
    resp.on_hover_text(tooltip)
}

/// Drags the frameless window and toggles maximize on a title-bar double-click.
fn handle_title_drag(ui: &Ui, response: &egui::Response) {
    if response.drag_started() {
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
    } else if response.double_clicked() {
        let maximized = ui.ctx().input(|i| i.viewport().maximized.unwrap_or(false));
        ui.ctx()
            .send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
    }
}

fn title_bar_brand(ui: &mut Ui, bar_h: f32, p: &Palette, has_icons: bool) {
    let font = FontId::new(22.0, theme::semibold_family());
    let galley = ui
        .painter()
        .layout_no_wrap("RustRinth".to_owned(), font, p.text_primary);
    let width = 24.0 + 8.0 + galley.size().x;
    let (rect, response) = ui.allocate_exact_size(vec2(width, bar_h), Sense::click_and_drag());
    handle_title_drag(ui, &response);
    let icon_rect =
        Rect::from_center_size(pos2(rect.left() + 12.0, rect.center().y), vec2(24.0, 24.0));
    icons::paint_icon(
        ui.painter(),
        icon_rect,
        IconKind::BrandMark,
        p.accent,
        has_icons,
    );
    let text_pos = pos2(rect.left() + 32.0, rect.center().y - galley.size().y * 0.5);
    ui.painter().galley(text_pos, galley, p.text_primary);
}

/// Empty stretch of the title bar: drag to move, double-click to maximize.
fn title_bar_drag_space(ui: &mut Ui, bar_h: f32) {
    let width = ui.available_width();
    if width <= 0.0 || !width.is_finite() {
        return;
    }
    let (_, response) = ui.allocate_exact_size(vec2(width, bar_h), Sense::click_and_drag());
    handle_title_drag(ui, &response);
}

/// Custom window control: minimize, maximize/restore, or close.
fn window_control_btn(
    ui: &mut Ui,
    icon: IconKind,
    close: bool,
    tooltip: &str,
    p: &Palette,
    has_icons: bool,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(42.0, 32.0), Sense::click());
    if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let ht = ui
        .ctx()
        .animate_bool_responsive(response.id, response.hovered());
    let pressed = response.is_pointer_button_down_on();
    if ht > 0.01 || pressed {
        let background = if close {
            if pressed {
                Palette::blend(p.danger, Color32::BLACK, 0.18)
            } else {
                Palette::tint(p.danger, (ht * 235.0) as u8)
            }
        } else if pressed {
            Palette::tint(Color32::WHITE, 40)
        } else {
            Palette::tint(Color32::WHITE, (ht * 24.0) as u8)
        };
        ui.painter()
            .rect_filled(rect, CornerRadius::same(8), background);
    }
    let fg = if close {
        Palette::blend(p.text_secondary, Color32::WHITE, ht)
    } else {
        Palette::blend(p.text_secondary, p.text_primary, ht)
    };
    icons::paint_icon(
        ui.painter(),
        Rect::from_center_size(rect.center(), vec2(16.0, 16.0)),
        icon,
        fg,
        has_icons,
    );
    response.on_hover_text(tooltip)
}

fn window_controls(ui: &mut Ui, p: &Palette, has_icons: bool) {
    let maximized = ui.ctx().input(|i| i.viewport().maximized.unwrap_or(false));
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        if window_control_btn(ui, IconKind::Close, true, "Close", p, has_icons).clicked() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if window_control_btn(
            ui,
            if maximized {
                IconKind::Restore
            } else {
                IconKind::Maximize
            },
            false,
            if maximized { "Restore" } else { "Maximize" },
            p,
            has_icons,
        )
        .clicked()
        {
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
        }
        if window_control_btn(ui, IconKind::Minimize, false, "Minimize", p, has_icons).clicked() {
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        }
    });
}

/// Renders history controls, breadcrumbs, running status and the sidebar toggle.
#[allow(clippy::too_many_arguments)]
pub fn show_top_bar(
    ui: &mut Ui,
    active_tab: &Tab,
    instances: &[Instance],
    project_title: Option<&str>,
    can_back: bool,
    can_forward: bool,
    sidebar_open: &mut bool,
    unread: bool,
    job: &super::downloads::DownloadJobState,
    phase: f32,
    running_count: usize,
    p: &Palette,
    has_icons: bool,
    actions: &mut Vec<UiAction>,
) {
    let bar_h = 28.0;
    let total_h = ui.available_height().max(bar_h);

    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), total_h),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;

            title_bar_brand(ui, bar_h, p, has_icons);
            ui.add_space(4.0);

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                window_controls(ui, p, has_icons);
                ui.add_space(4.0);
                if top_bar_icon_btn(
                    ui,
                    IconKind::SidebarToggle,
                    bar_h,
                    *sidebar_open,
                    true,
                    if *sidebar_open {
                        "Hide sidebar (Ctrl+B)"
                    } else {
                        "Show sidebar (Ctrl+B)"
                    },
                    p,
                    has_icons,
                )
                .clicked()
                {
                    *sidebar_open = !*sidebar_open;
                }
                let download = top_bar_icon_btn(
                    ui,
                    IconKind::Download,
                    bar_h,
                    job.active,
                    true,
                    if job.active {
                        "View progress"
                    } else {
                        "Downloads"
                    },
                    p,
                    has_icons,
                );
                super::downloads::widget(&download, ui, job, p, phase);
                let bell = top_bar_icon_btn(
                    ui,
                    IconKind::Bell,
                    bar_h,
                    false,
                    true,
                    "Notifications (Ctrl+J)",
                    p,
                    has_icons,
                );
                if unread {
                    ui.painter().circle_filled(
                        bell.rect.right_top() + vec2(-5.0, 5.0),
                        3.0,
                        p.accent,
                    );
                }
                if bell.clicked() {
                    actions.push(UiAction::Notifications);
                }
                if top_bar_icon_btn(
                    ui,
                    IconKind::Search,
                    bar_h,
                    false,
                    true,
                    "Quick open (Ctrl+K)",
                    p,
                    has_icons,
                )
                .clicked()
                {
                    actions.push(UiAction::QuickOpen);
                }
                if !*sidebar_open && running_count > 0 {
                    components::status_pill(ui, &format!("{running_count} running"), p.accent);
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    // Ghost history buttons
                    if top_bar_icon_btn(
                        ui,
                        IconKind::ChevronLeft,
                        bar_h,
                        false,
                        can_back,
                        "Back (Alt+Left)",
                        p,
                        has_icons,
                    )
                    .clicked()
                    {
                        actions.push(UiAction::NavigateBack);
                    }
                    if top_bar_icon_btn(
                        ui,
                        IconKind::ChevronRight,
                        bar_h,
                        false,
                        can_forward,
                        "Forward (Alt+Right)",
                        p,
                        has_icons,
                    )
                    .clicked()
                    {
                        actions.push(UiAction::NavigateForward);
                    }

                    ui.add_space(2.0);

                    // Breadcrumb trail (exact midline alignment)
                    let crumb_font = FontId::new(15.0, theme::semibold_family());
                    match active_tab {
                        Tab::Instances => {
                            top_bar_label(ui, "Library", crumb_font, p.text_primary, bar_h, false);
                        }
                        Tab::InstanceDetail(id) => {
                            if top_bar_label(
                                ui,
                                "Library",
                                crumb_font.clone(),
                                p.text_muted,
                                bar_h,
                                true,
                            )
                            .clicked()
                            {
                                actions.push(UiAction::Navigate(Tab::Instances));
                            }
                            icons::icon_widget(
                                ui,
                                IconKind::ChevronRight,
                                14.0,
                                p.text_muted,
                                has_icons,
                            );
                            let name = instances
                                .iter()
                                .find(|i| &i.id == id)
                                .map(|i| i.name.as_str())
                                .unwrap_or("Instance");
                            top_bar_label(ui, name, crumb_font, p.text_primary, bar_h, false);
                        }
                        Tab::Search => {
                            top_bar_label(ui, "Discover", crumb_font, p.text_primary, bar_h, false);
                        }
                        Tab::ProjectDetail(_) => {
                            if top_bar_label(
                                ui,
                                "Discover",
                                crumb_font.clone(),
                                p.text_muted,
                                bar_h,
                                true,
                            )
                            .clicked()
                            {
                                actions.push(UiAction::Navigate(Tab::Search));
                            }
                            icons::icon_widget(
                                ui,
                                IconKind::ChevronRight,
                                14.0,
                                p.text_muted,
                                has_icons,
                            );
                            top_bar_label(
                                ui,
                                project_title.unwrap_or("Project"),
                                crumb_font,
                                p.text_primary,
                                bar_h,
                                false,
                            );
                        }
                        Tab::Accounts => {
                            top_bar_label(
                                ui,
                                "Accounts & Java",
                                crumb_font,
                                p.text_primary,
                                bar_h,
                                false,
                            );
                        }
                        Tab::Settings => {
                            top_bar_label(ui, "Settings", crumb_font, p.text_primary, bar_h, false);
                        }
                    }

                    title_bar_drag_space(ui, bar_h);
                });
            });
        },
    );
}

/// Invisible edge/corner hit areas keep a frameless window resizable.
pub fn show_window_resize_handles(ctx: &egui::Context) {
    if ctx.input(|i| i.viewport().maximized.unwrap_or(false)) {
        return;
    }
    let Some(pos) = ctx.input(|i| i.pointer.hover_pos()) else {
        return;
    };
    let bounds = ctx.viewport_rect().shrink(0.5);
    const EDGE: f32 = 5.0;
    const CORNER: f32 = 12.0;
    let near_left = pos.x <= bounds.left() + EDGE;
    let near_right = pos.x >= bounds.right() - EDGE;
    let near_top = pos.y <= bounds.top() + EDGE;
    let near_bottom = pos.y >= bounds.bottom() - EDGE;
    if !(near_left || near_right || near_top || near_bottom) {
        return;
    }
    let in_vertical_edge = pos.y >= bounds.top() + CORNER && pos.y <= bounds.bottom() - CORNER;
    let in_horizontal_edge = pos.x >= bounds.left() + CORNER && pos.x <= bounds.right() - CORNER;

    use egui::viewport::ResizeDirection;
    let (direction, cursor) = if near_left && near_top {
        (ResizeDirection::NorthWest, CursorIcon::ResizeNwSe)
    } else if near_right && near_top {
        (ResizeDirection::NorthEast, CursorIcon::ResizeNeSw)
    } else if near_left && near_bottom {
        (ResizeDirection::SouthWest, CursorIcon::ResizeNeSw)
    } else if near_right && near_bottom {
        (ResizeDirection::SouthEast, CursorIcon::ResizeNwSe)
    } else if near_top && in_horizontal_edge {
        (ResizeDirection::North, CursorIcon::ResizeVertical)
    } else if near_bottom && in_horizontal_edge {
        (ResizeDirection::South, CursorIcon::ResizeVertical)
    } else if near_left && in_vertical_edge {
        (ResizeDirection::West, CursorIcon::ResizeHorizontal)
    } else if near_right && in_vertical_edge {
        (ResizeDirection::East, CursorIcon::ResizeHorizontal)
    } else {
        return;
    };
    ctx.set_cursor_icon(cursor);
    if ctx.input(|i| i.pointer.primary_pressed()) {
        ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(direction));
    }
}

/// Renders the desktop icon rail with Library, Discover, instance shortcuts and Settings.
#[allow(clippy::too_many_arguments)]
pub fn show_left_rail(
    ui: &mut Ui,
    active_tab: &Tab,
    instances: &[Instance],
    running_pids: &HashMap<String, u32>,
    instance_icons: &HashMap<String, TextureHandle>,
    sidebar_open: bool,
    p: &Palette,
    has_icons: bool,
    actions: &mut Vec<UiAction>,
) {
    ui.vertical_centered(|ui| {
        ui.spacing_mut().item_spacing.y = 4.0;

        let lib_active = matches!(active_tab, Tab::Instances);
        let lib_sub = matches!(active_tab, Tab::InstanceDetail(_));
        if rail_nav_btn(
            ui,
            IconKind::Play,
            "Library (Ctrl+1)",
            lib_active,
            lib_sub,
            p,
            has_icons,
        )
        .clicked()
        {
            actions.push(UiAction::Navigate(Tab::Instances));
        }

        let disc_active = matches!(active_tab, Tab::Search);
        let disc_sub = matches!(active_tab, Tab::ProjectDetail(_));
        if rail_nav_btn(
            ui,
            IconKind::Compass,
            "Discover (Ctrl+F)",
            disc_active,
            disc_sub,
            p,
            has_icons,
        )
        .clicked()
        {
            actions.push(UiAction::Navigate(Tab::Search));
        }

        // Subtle short divider
        let (d_rect, _) = ui.allocate_exact_size(vec2(24.0, 1.0), Sense::hover());
        ui.painter()
            .rect_filled(d_rect, CornerRadius::ZERO, p.border_subtle);

        // Quick-switch instance icons (up to 6)
        for inst in instances.iter().take(6) {
            let is_open = matches!(active_tab, Tab::InstanceDetail(id) if id == &inst.id);
            let is_running = running_pids.contains_key(&inst.id);
            let color = theme::loader_color(&inst.loader);
            let tex = instance_icons.get(&inst.id);

            let (rect, resp) = ui.allocate_exact_size(vec2(42.0, 42.0), Sense::click());
            if resp.hovered() {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            }
            let ht = ui.ctx().animate_bool_responsive(resp.id, resp.hovered());

            let radius = if is_open || ht > 0.3 { 10 } else { 13 };
            icons::paint_instance_icon(ui, rect, tex, &inst.id, radius);

            if is_open || is_running {
                ui.painter().rect_stroke(
                    rect,
                    CornerRadius::same(radius),
                    Stroke::new(1.5, if is_running { p.accent } else { color }),
                    StrokeKind::Inside,
                );
            }
            if is_running {
                let dot = pos2(rect.right() - 4.0, rect.bottom() - 4.0);
                ui.painter().circle_filled(dot, 5.5, p.bg_chrome);
                ui.painter().circle_filled(dot, 3.8, p.accent);
            }

            if resp
                .on_hover_text(format!("{} (MC {})", inst.name, inst.mc_version))
                .clicked()
            {
                actions.push(UiAction::OpenInstanceDetail(inst.id.clone()));
            }
        }

        // Keep Settings anchored below the instance shortcuts.
        ui.with_layout(Layout::bottom_up(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;

            if !sidebar_open
                && rail_nav_btn(
                    ui,
                    IconKind::User,
                    "Accounts & Java",
                    matches!(active_tab, Tab::Accounts),
                    false,
                    p,
                    has_icons,
                )
                .clicked()
            {
                actions.push(UiAction::Navigate(Tab::Accounts));
            }
            let settings_active = matches!(active_tab, Tab::Settings);
            if rail_nav_btn(
                ui,
                IconKind::Settings,
                "Settings (Ctrl+,)",
                settings_active,
                false,
                p,
                has_icons,
            )
            .clicked()
            {
                actions.push(UiAction::Navigate(Tab::Settings));
            }
        });
    });
}

#[allow(clippy::too_many_arguments)]
fn rail_nav_btn(
    ui: &mut Ui,
    kind: IconKind,
    tooltip: &str,
    active: bool,
    subpage: bool,
    p: &Palette,
    has_icons: bool,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(48.0, 48.0), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let ht = ui.ctx().animate_bool_responsive(resp.id, resp.hovered());

    let (bg, fg) = if active {
        (Palette::tint(p.accent, (64.0 + ht * 14.0) as u8), p.accent)
    } else if subpage {
        (
            Palette::blend(p.bg_card, p.bg_card_hover, ht),
            p.text_primary,
        )
    } else {
        (
            Palette::tint(Color32::WHITE, (ht * 18.0) as u8),
            Palette::blend(p.text_secondary, p.text_primary, ht),
        )
    };
    if bg != Color32::TRANSPARENT {
        ui.painter().rect_filled(rect, CornerRadius::same(24), bg);
    }
    icons::paint_icon(
        ui.painter(),
        Rect::from_center_size(rect.center(), vec2(22.0, 22.0)),
        kind,
        fg,
        has_icons,
    );
    resp.on_hover_text(tooltip)
}

/// The right sidebar shows the current account and active game sessions.
pub fn show_right_sidebar(
    ui: &mut Ui,
    state: &InstancesState,
    active_account: Option<&str>,
    p: &Palette,
    has_icons: bool,
    actions: &mut Vec<UiAction>,
) {
    ScrollArea::vertical()
        .id_salt("right_sidebar_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            let card = components::card_frame(p, false).inner_margin(Margin::same(12));

            ui.label(components::section_heading("Player", p));
            let account = card
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let name = active_account.unwrap_or("Add account");
                        if active_account.is_some() {
                            components::rounded_icon(ui, None, IconKind::User, p.accent, 36.0, 8);
                        } else {
                            icons::icon_widget(ui, IconKind::User, 30.0, p.text_muted, has_icons);
                        }
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 1.0;
                            ui.label(components::semibold_text(name, 15.0, p.text_primary));
                            ui.label(components::muted_text("Minecraft account", 12.0, p));
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            icons::icon_widget(
                                ui,
                                IconKind::ChevronRight,
                                15.0,
                                p.text_muted,
                                has_icons,
                            );
                        });
                    });
                })
                .response
                .interact(Sense::click())
                .on_hover_cursor(CursorIcon::PointingHand)
                .on_hover_text("Manage accounts and Java");
            if account.clicked() {
                actions.push(UiAction::Navigate(Tab::Accounts));
            }

            ui.add_space(4.0);
            ui.label(components::section_heading("Game activity", p));
            card.show(ui, |ui| {
                ui.set_width(ui.available_width());
                if state.running_pids.is_empty() && state.launching_ids.is_empty() {
                    ui.label(components::muted_text("No active instances", 13.0, p));
                }
                for instance in &state.items {
                    let status = if state.running_pids.contains_key(&instance.id) {
                        "Running"
                    } else if state.launching_ids.contains(&instance.id) {
                        "Launching…"
                    } else {
                        continue;
                    };
                    ui.push_id(&instance.id, |ui| {
                        if components::link_label(ui, &instance.name, p.text_primary, 14.0)
                            .clicked()
                        {
                            actions.push(UiAction::OpenInstanceDetail(instance.id.clone()));
                        }
                        ui.label(components::muted_text(status, 12.0, p));
                    });
                }
            });
        });
}

/// Floating centered modal for creating a new Minecraft instance.
pub fn show_create_instance_modal(
    ctx: &egui::Context,
    open: &mut bool,
    state: &mut InstancesState,
    p: &Palette,
    has_icons: bool,
    actions: &mut Vec<UiAction>,
) {
    components::modal_dialog(
        ctx,
        "create_instance_modal",
        "Create Instance",
        480.0,
        p,
        has_icons,
        open,
        |ui| {
            ui.spacing_mut().item_spacing.y = 12.0;

            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 5.0;
                ui.label(components::muted_text("Instance name", 12.0, p));
                let resp = ui.add_sized(
                    vec2(ui.available_width(), 34.0),
                    TextEdit::singleline(&mut state.new_name)
                        .hint_text("e.g. Fabric Survival")
                        .margin(Margin::symmetric(10, 7)),
                );
                let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let can_create = !state.busy
                    && !state.is_creating
                    && !state.new_name.trim().is_empty()
                    && state.new_mc_version.is_some();
                if enter && can_create {
                    actions.push(UiAction::CreateInstance);
                }
            });

            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                ui.label(components::muted_text("Mod loader", 12.0, p));
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                    for &choice in LoaderChoice::ALL {
                        let color = theme::loader_color(choice.to_loader().as_str());
                        if components::filter_chip(
                            ui,
                            choice.to_loader().display_name(),
                            state.new_loader == choice,
                            color,
                            p,
                        )
                        .clicked()
                            && state.new_loader != choice
                        {
                            state.new_loader = choice;
                            state.new_loader_versions.clear();
                            state.new_loader_version = None;
                            if choice != LoaderChoice::Vanilla {
                                actions.push(UiAction::FetchCreateLoaderVersions);
                            }
                        }
                    }
                });
            });

            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 5.0;
                    ui.label(components::muted_text("Minecraft version", 12.0, p));
                    let selected_label = state.new_mc_version.as_deref().unwrap_or(
                        if state.mc_versions.is_empty() {
                            "Loading..."
                        } else {
                            "Select version"
                        },
                    );
                    egui::ComboBox::from_id_salt("create_mc_ver")
                        .width(190.0)
                        .selected_text(selected_label)
                        .show_ui(ui, |ui| {
                            for ver in &state.mc_versions {
                                let is_sel = state.new_mc_version.as_deref() == Some(ver.as_str());
                                if ui.selectable_label(is_sel, ver).clicked() {
                                    state.new_mc_version = Some(ver.clone());
                                    state.new_loader_version = None;
                                    if state.new_loader != LoaderChoice::Vanilla {
                                        actions.push(UiAction::FetchCreateLoaderVersions);
                                    }
                                }
                            }
                        });
                });

                ui.add_space(10.0);

                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 5.0;
                    ui.label(components::muted_text("Loader version", 12.0, p));
                    if state.new_loader == LoaderChoice::Vanilla {
                        ui.add_space(7.0);
                        ui.label(components::muted_text("Not needed for Vanilla", 12.0, p));
                    } else if state.loading_loader_versions {
                        ui.add_space(5.0);
                        ui.horizontal(|ui| {
                            let (sr, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                            let t = ui.input(|i| i.time) as f32;
                            components::paint_spinner(ui.painter(), sr.center(), 6.5, t, p.accent);
                            ui.label(components::muted_text("Loading versions...", 12.0, p));
                        });
                    } else {
                        let label = state
                            .new_loader_version
                            .as_deref()
                            .unwrap_or("Select loader version");
                        egui::ComboBox::from_id_salt("create_loader_ver")
                            .width(220.0)
                            .selected_text(label)
                            .show_ui(ui, |ui| {
                                for ver in &state.new_loader_versions {
                                    let is_sel =
                                        state.new_loader_version.as_deref() == Some(ver.as_str());
                                    if ui.selectable_label(is_sel, ver).clicked() {
                                        state.new_loader_version = Some(ver.clone());
                                    }
                                }
                            });
                    }
                });
            });

            components::h_divider(ui, p);

            let can_create = !state.busy
                && !state.is_creating
                && !state.new_name.trim().is_empty()
                && state.new_mc_version.is_some();
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if components::primary_btn(
                    ui,
                    if state.is_creating {
                        "Creating..."
                    } else {
                        "Create Instance"
                    },
                    Some(IconKind::Plus),
                    can_create,
                    p,
                    has_icons,
                )
                .clicked()
                {
                    actions.push(UiAction::CreateInstance);
                }
                if components::secondary_btn(ui, "Cancel", None, true, p, has_icons).clicked() {
                    state.create_modal_open = false;
                }
            });
        },
    );
}

/// Floating centered confirmation modal before permanently deleting an instance.
pub fn show_delete_confirm_modal(
    ctx: &egui::Context,
    confirm_delete_id: &mut Option<String>,
    instances: &[Instance],
    p: &Palette,
    has_icons: bool,
) -> Option<String> {
    let target_id = confirm_delete_id.clone()?;
    let target_name = instances
        .iter()
        .find(|i| i.id == target_id)
        .map(|i| i.name.clone())
        .unwrap_or_else(|| "this instance".to_string());

    let mut open = true;
    let mut confirmed = false;
    let mut cancel_clicked = false;

    components::modal_dialog(
        ctx,
        "delete_instance_modal",
        "Delete Instance?",
        410.0,
        p,
        has_icons,
        &mut open,
        |ui| {
            ui.spacing_mut().item_spacing.y = 14.0;
            ui.label(
                RichText::new(format!(
                    "Are you sure you want to permanently delete \"{target_name}\"? This removes its mods, configs, and worlds from disk."
                ))
                .size(13.0)
                .color(p.text_secondary),
            );
            components::h_divider(ui, p);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if components::danger_btn(
                    ui,
                    "Delete Permanently",
                    Some(IconKind::Trash),
                    true,
                    p,
                    has_icons,
                )
                .clicked()
                {
                    confirmed = true;
                }
                if components::secondary_btn(ui, "Cancel", None, true, p, has_icons).clicked() {
                    cancel_clicked = true;
                }
            });
        },
    );

    if cancel_clicked {
        open = false;
    }

    if confirmed {
        *confirm_delete_id = None;
        Some(target_id)
    } else {
        if !open {
            *confirm_delete_id = None;
        }
        None
    }
}

/// Floating bottom-right toast notification card with soft shadow and close button.
pub fn show_toast_overlay(
    ctx: &egui::Context,
    toast: &mut Option<(String, std::time::Instant)>,
    p: &Palette,
    has_icons: bool,
) {
    let Some((msg, _)) = toast.as_ref() else {
        return;
    };
    let message = msg.clone();
    let is_error = {
        let lc = message.to_ascii_lowercase();
        lc.contains("fail")
            || lc.contains("error")
            || lc.contains("cannot")
            || lc.contains("refusing")
    };
    let accent = if is_error { p.danger } else { p.accent };

    let mut dismiss = false;
    Area::new(Id::unique("toast_overlay"))
        .order(Order::Foreground)
        .anchor(Align2::RIGHT_BOTTOM, vec2(-20.0, -20.0))
        .show(ctx, |ui| {
            Frame::new()
                .fill(p.bg_elevated)
                .stroke(Stroke::new(1.0, Palette::tint(accent, 140)))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::symmetric(14, 10))
                .shadow(Shadow {
                    offset: [0, 8],
                    blur: 24,
                    spread: 0,
                    color: Color32::from_black_alpha(150),
                })
                .show(ui, |ui| {
                    ui.set_max_width(420.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        let (dot_r, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                        ui.painter().circle_filled(dot_r.center(), 4.0, accent);
                        ui.allocate_ui_with_layout(
                            vec2(366.0, 22.0),
                            Layout::top_down(Align::Min),
                            |ui| {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&message).size(12.5).color(p.text_primary),
                                    )
                                    .truncate(),
                                );
                            },
                        );
                        if components::icon_btn(
                            ui,
                            IconKind::Close,
                            22.0,
                            false,
                            true,
                            "Dismiss",
                            p,
                            has_icons,
                        )
                        .clicked()
                        {
                            dismiss = true;
                        }
                    });
                });
        });

    if dismiss {
        *toast = None;
    }
}
