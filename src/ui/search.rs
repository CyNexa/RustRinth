//! Modrinth Discover view with type pill tabs, sort/version/loader/category filters,
//! downscaled rounded icons, shimmer skeleton cards, and one-click install.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use egui::{
    Align, CornerRadius, Layout, Margin, RichText, ScrollArea, Stroke, TextureHandle, Ui, vec2,
};

use crate::api::{ProjectHit, SearchSort};
use crate::ui::components;
use crate::ui::helpers::{format_compact_count, format_project_type};
use crate::ui::icons::{self, IconKind};
use crate::ui::theme::{self, Palette};
use crate::ui::types::{InstanceChoice, LoaderChoice, ProjectTypeChoice, UiAction};

/// Number of results requested per search page.
pub const SEARCH_PAGE_SIZE: u32 = 20;

const CATEGORIES: &[(&str, &str)] = &[
    ("All", ""),
    ("Optimization", "optimization"),
    ("Adventure", "adventure"),
    ("Technology", "technology"),
    ("Magic", "magic"),
    ("Utility", "utility"),
    ("Decoration", "decoration"),
    ("Library", "library"),
];

/// UI state for the Discover Content tab.
#[derive(Debug, Default)]
pub struct SearchState {
    pub locks: super::locks::Locks,
    pub query: String,
    pub focus_query: bool,
    pub reset_scroll: bool,
    pub query_due: Option<Instant>,
    pub project_type: ProjectTypeChoice,
    pub sort: SearchSort,
    pub category: Option<String>,
    pub mc_version: Option<String>,
    pub loader: Option<LoaderChoice>,
    pub target_instance_id: Option<String>,
    pub offset: u32,
    pub is_loading: bool,
    pub error: Option<String>,
    pub results: Vec<ProjectHit>,
    pub total_hits: u32,
    pub installed_project_ids: HashSet<String>,
    pub installed_version_ids: HashSet<String>,
    pub installing_project_id: Option<String>,
}

/// Renders the Discover Content view.
#[allow(clippy::too_many_arguments)]
pub fn show(
    ui: &mut Ui,
    state: &mut SearchState,
    instance_choices: &[InstanceChoice],
    icon_cache: &HashMap<String, TextureHandle>,
    shimmer_phase: f32,
    p: &Palette,
    has_icons: bool,
    actions: &mut Vec<UiAction>,
) {
    ui.spacing_mut().item_spacing.y = 12.0;

    // Header + right-aligned Target Instance picker
    ui.horizontal(|ui| {
        ui.label(components::page_heading("Discover", p));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let selected_label = state
                .target_instance_id
                .as_deref()
                .and_then(|id| instance_choices.iter().find(|c| c.id == id))
                .map(|c| c.label.as_str())
                .unwrap_or(if instance_choices.is_empty() {
                    "No instances"
                } else {
                    "Select instance"
                });
            egui::ComboBox::from_id_salt("discover_target_inst")
                .width(195.0)
                .selected_text(selected_label)
                .show_ui(ui, |ui| {
                    for choice in instance_choices {
                        let is_sel =
                            state.target_instance_id.as_deref() == Some(choice.id.as_str());
                        if ui.selectable_label(is_sel, &choice.label).clicked() {
                            actions.push(UiAction::SelectTargetInstance(choice.id.clone()));
                        }
                    }
                });
            ui.label(components::muted_text("Install to:", 12.0, p));
        });
    });

    // Horizontal Type Pill Tabs
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        for &pt in ProjectTypeChoice::ALL {
            if components::pill_tab(ui, pt.plural_label(), state.project_type == pt, p).clicked()
                && state.project_type != pt
            {
                state.project_type = pt;
                state.category = None;
                actions.push(UiAction::SubmitSearch);
            }
        }
    });

    // Search toolbar. Version, loader, and category filters live in the right panel.
    components::card_frame(p, false)
        .inner_margin(Margin::symmetric(12, 9))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());

            // Typing searches after a short pause; Enter submits immediately.
            let row_w = ui.available_width();
            ui.allocate_ui_with_layout(
                vec2(row_w, components::SEARCH_HEIGHT),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let search_w = (row_w - 225.0).clamp(150.0, 760.0);
                    let (query_input, submitted) = components::search_bar(
                        ui,
                        &mut state.query,
                        "Search Modrinth…",
                        search_w,
                        p,
                        has_icons,
                    );
                    if std::mem::take(&mut state.focus_query) {
                        query_input.request_focus();
                    }
                    if submitted {
                        actions.push(UiAction::SubmitSearch);
                    } else if query_input.changed() {
                        state.query_due = Some(Instant::now() + Duration::from_millis(300));
                    }
                    if components::icon_btn(
                        ui,
                        IconKind::Refresh,
                        components::ACTION_HEIGHT,
                        false,
                        !state.is_loading,
                        "Refresh from Modrinth",
                        p,
                        has_icons,
                    )
                    .clicked()
                    {
                        actions.push(UiAction::RefreshSearch);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        egui::ComboBox::from_id_salt("discover_sort")
                            .width(120.0)
                            .selected_text(state.sort.display_name())
                            .show_ui(ui, |ui| {
                                for &s in SearchSort::ALL {
                                    if ui
                                        .selectable_label(state.sort == s, s.display_name())
                                        .clicked()
                                        && state.sort != s
                                    {
                                        state.sort = s;
                                        actions.push(UiAction::SubmitSearch);
                                    }
                                }
                            });
                        ui.label(components::muted_text("Sort:", 11.5, p));
                    });
                },
            );
        });

    if let Some(due) = state.query_due {
        let remaining = due.saturating_duration_since(Instant::now());
        if !remaining.is_zero() {
            ui.ctx().request_repaint_after(remaining);
        } else if !actions
            .iter()
            .any(|action| matches!(action, UiAction::SubmitSearch | UiAction::RefreshSearch))
        {
            actions.push(UiAction::SubmitSearch);
        }
    }

    // Status line
    if state.is_loading {
        ui.label(components::muted_text("Searching Modrinth…", 12.0, p));
    } else if let Some(err) = &state.error {
        components::card_frame(p, false).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(components::section_heading("Couldn’t load results", p));
            ui.add(egui::Label::new(components::muted_text(err, 13.0, p)).truncate());
            if components::secondary_btn(
                ui,
                "Try again",
                Some(IconKind::Refresh),
                true,
                p,
                has_icons,
            )
            .clicked()
            {
                actions.push(UiAction::RefreshSearch);
            }
        });
        return;
    } else if !state.results.is_empty() {
        let start = state.offset + 1;
        let end = state.offset + state.results.len() as u32;
        ui.label(components::muted_text(
            format!(
                "Showing {start}–{end} of {} matches",
                format_compact_count(u64::from(state.total_hits))
            ),
            12.0,
            p,
        ));
    }

    // Results list
    let pagination_h = components::ACTION_HEIGHT;
    let list_h = (ui.available_height() - pagination_h - ui.spacing().item_spacing.y).max(100.0);

    let mut results = ScrollArea::vertical()
        .id_salt("discover_results_scroll")
        .max_height(list_h)
        .auto_shrink([false, false]);
    if std::mem::take(&mut state.reset_scroll) {
        results = results.vertical_scroll_offset(0.0);
    }
    results.show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 9.0;
        if state.is_loading {
            for idx in 0..5 {
                let phase = (shimmer_phase + idx as f32 * 0.09) % 1.0;
                components::card_frame(p, false)
                    .inner_margin(Margin::same(12))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            components::shimmer_box(ui, vec2(60.0, 60.0), 12, phase, p);
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 7.0;
                                components::shimmer_box(ui, vec2(210.0, 16.0), 5, phase, p);
                                components::shimmer_box(ui, vec2(380.0, 12.0), 5, phase, p);
                                components::shimmer_box(ui, vec2(150.0, 16.0), 8, phase, p);
                            });
                        });
                    });
            }
        } else if state.results.is_empty() {
            components::card_frame(p, false)
                .inner_margin(Margin::same(32))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.vertical_centered(|ui| {
                        icons::icon_widget(ui, IconKind::Search, 28.0, p.text_muted, has_icons);
                        ui.add_space(4.0);
                        ui.label(components::semibold_text(
                            "Nothing matched your search",
                            15.0,
                            p.text_primary,
                        ));
                        ui.label(components::muted_text(
                            "Try a broader keyword, switch tabs, or clear filters.",
                            12.5,
                            p,
                        ));
                        if components::secondary_btn(
                            ui,
                            "Reset search",
                            Some(IconKind::Refresh),
                            true,
                            p,
                            has_icons,
                        )
                        .clicked()
                        {
                            state.query.clear();
                            state.mc_version = None;
                            state.loader = None;
                            state.category = None;
                            actions.push(UiAction::SubmitSearch);
                        }
                    });
                });
        } else {
            for hit in &state.results {
                show_project_card(ui, state, hit, icon_cache, p, has_icons, actions);
            }
        }
    });

    // Pagination bar
    if state.is_loading || state.results.is_empty() {
        return;
    }
    let can_prev = !state.is_loading && state.offset > 0;
    let can_next = !state.is_loading && state.offset + SEARCH_PAGE_SIZE < state.total_hits;
    let current_page = (state.offset / SEARCH_PAGE_SIZE) + 1;
    let total_pages = state.total_hits.div_ceil(SEARCH_PAGE_SIZE).max(1);
    ui.horizontal(|ui| {
        if components::secondary_btn(
            ui,
            "Prev",
            Some(IconKind::ChevronLeft),
            can_prev,
            p,
            has_icons,
        )
        .clicked()
        {
            actions.push(UiAction::SearchPrevPage);
        }
        ui.label(components::muted_text(
            format!("Page {current_page} of {total_pages}"),
            12.0,
            p,
        ));
        if components::secondary_btn(
            ui,
            "Next",
            Some(IconKind::ChevronRight),
            can_next,
            p,
            has_icons,
        )
        .clicked()
        {
            actions.push(UiAction::SearchNextPage);
        }
    });
}

/// Renders Discover version, loader, and category filters in the right sidebar.
pub fn show_filter_panel(
    ui: &mut Ui,
    state: &mut SearchState,
    mc_versions: &[String],
    p: &Palette,
    has_icons: bool,
    actions: &mut Vec<UiAction>,
) {
    ScrollArea::vertical()
        .id_salt("discover_filters_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;

            let active_filters = usize::from(state.mc_version.is_some())
                + usize::from(state.loader.is_some())
                + usize::from(state.category.is_some());
            ui.horizontal(|ui| {
                ui.label(components::section_heading("Filters", p));
                if active_filters > 0 {
                    components::badge(ui, active_filters.to_string(), p.accent);
                }
            });

            components::card_frame(p, false)
                .inner_margin(Margin::same(12))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 8.0;

                    ui.label(components::muted_text("Minecraft version", 12.0, p));
                    let mc_label = state.mc_version.as_deref().unwrap_or("Any version");
                    egui::ComboBox::from_id_salt("discover_mc_ver")
                        .width(ui.available_width())
                        .selected_text(mc_label)
                        .show_ui(ui, |ui| {
                            if ui
                                .selectable_label(state.mc_version.is_none(), "Any version")
                                .clicked()
                                && state.mc_version.is_some()
                            {
                                state.mc_version = None;
                                actions.push(UiAction::SubmitSearch);
                            }
                            for ver in mc_versions {
                                let is_sel = state.mc_version.as_deref() == Some(ver.as_str());
                                if ui.selectable_label(is_sel, ver).clicked() {
                                    state.mc_version = Some(ver.clone());
                                    actions.push(UiAction::SubmitSearch);
                                }
                            }
                        });

                    ui.add_space(4.0);
                    ui.label(components::muted_text("Mod loader", 12.0, p));
                    let loader_label = state
                        .loader
                        .map(|l| l.to_loader().display_name())
                        .unwrap_or("Any loader");
                    egui::ComboBox::from_id_salt("discover_loader")
                        .width(ui.available_width())
                        .selected_text(loader_label)
                        .show_ui(ui, |ui| {
                            if ui
                                .selectable_label(state.loader.is_none(), "Any loader")
                                .clicked()
                                && state.loader.is_some()
                            {
                                state.loader = None;
                                actions.push(UiAction::SubmitSearch);
                            }
                            for &lc in LoaderChoice::MODDED {
                                if ui
                                    .selectable_label(
                                        state.loader == Some(lc),
                                        lc.to_loader().display_name(),
                                    )
                                    .clicked()
                                {
                                    state.loader = Some(lc);
                                    actions.push(UiAction::SubmitSearch);
                                }
                            }
                        });

                    ui.add_space(4.0);
                    ui.label(components::muted_text("Category", 12.0, p));
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                        for &(label, val) in CATEGORIES {
                            let active = if val.is_empty() {
                                state.category.is_none()
                            } else {
                                state.category.as_deref() == Some(val)
                            };
                            if components::filter_chip(ui, label, active, p.accent, p).clicked() {
                                let next = (!val.is_empty()).then(|| val.to_string());
                                if state.category != next {
                                    state.category = next;
                                    actions.push(UiAction::SubmitSearch);
                                }
                            }
                        }
                    });
                });

            if active_filters > 0
                && components::secondary_btn(
                    ui,
                    "Clear filters",
                    Some(IconKind::Close),
                    true,
                    p,
                    has_icons,
                )
                .clicked()
            {
                state.mc_version = None;
                state.loader = None;
                state.category = None;
                actions.push(UiAction::SubmitSearch);
            }
        });
}

fn show_project_card(
    ui: &mut Ui,
    state: &SearchState,
    hit: &ProjectHit,
    icon_cache: &HashMap<String, TextureHandle>,
    p: &Palette,
    has_icons: bool,
    actions: &mut Vec<UiAction>,
) {
    let type_color = theme::project_type_color(&hit.project_type, p);
    let tex = hit.icon_url.as_deref().and_then(|u| icon_cache.get(u));

    let is_modpack = hit.project_type.eq_ignore_ascii_case("modpack");
    let is_installed = !is_modpack && state.installed_project_ids.contains(&hit.project_id);
    let is_installing_this =
        state.installing_project_id.as_deref() == Some(hit.project_id.as_str());
    let blocked = state.locks.install(is_modpack);
    let any_installing = state.installing_project_id.is_some() || blocked.is_some();
    let can_install =
        !is_installed && !any_installing && (is_modpack || state.target_instance_id.is_some());

    let frame = components::card_frame(p, false).inner_margin(Margin::same(12));
    let resp = frame.show(ui, |ui| {
        let card_inner_w = ui.available_width();
        ui.set_width(card_inner_w);

        let icon_sz = 66.0;
        let gap = 14.0;
        let actions_w = 138.0;
        let mid_w = (card_inner_w - icon_sz - actions_w - gap * 2.0).max(120.0);

        ui.allocate_ui_with_layout(
            vec2(card_inner_w, 76.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = gap;

                components::rounded_icon(ui, tex, IconKind::Cube, type_color, icon_sz, 12);

                // Fixed-width middle column so right actions always pin flush to the right edge.
                ui.allocate_ui_with_layout(vec2(mid_w, 72.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(mid_w);
                    ui.spacing_mut().item_spacing.y = 4.0;

                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        if components::link_label(ui, &hit.title, p.text_primary, 17.0).clicked() {
                            actions.push(UiAction::OpenProjectDetail(hit.project_id.clone()));
                        }
                        ui.add(
                            egui::Label::new(components::muted_text(
                                format!("by {}", hit.author),
                                12.5,
                                p,
                            ))
                            .truncate(),
                        );
                    });

                    ui.add(
                        egui::Label::new(
                            RichText::new(&hit.description)
                                .size(14.0)
                                .color(p.text_secondary),
                        )
                        .truncate(),
                    );

                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        components::badge(ui, format_project_type(&hit.project_type), type_color);
                        let cats = if hit.display_categories.is_empty() {
                            &hit.categories
                        } else {
                            &hit.display_categories
                        };
                        for cat in cats.iter().take(3) {
                            components::badge(ui, cat, p.text_muted);
                        }
                        ui.add_space(4.0);
                        icons::icon_widget(ui, IconKind::Download, 14.0, p.text_muted, has_icons);
                        ui.label(components::muted_text(
                            format_compact_count(hit.downloads),
                            11.5,
                            p,
                        ));
                        icons::icon_widget(ui, IconKind::Heart, 14.0, p.text_muted, has_icons);
                        ui.label(components::muted_text(
                            format_compact_count(hit.follows),
                            11.5,
                            p,
                        ));
                    });
                });

                // Keep the install action aligned while the title opens project details.
                ui.allocate_ui_with_layout(
                    vec2(actions_w, components::ACTION_HEIGHT),
                    Layout::top_down(Align::Center),
                    |ui| {
                        let (label, icon, variant) = if is_installed {
                            (
                                "Installed",
                                Some(IconKind::Check),
                                components::BtnVariant::Secondary,
                            )
                        } else if is_installing_this {
                            (
                                "Installing...",
                                Some(IconKind::Refresh),
                                components::BtnVariant::Secondary,
                            )
                        } else if is_modpack {
                            (
                                "Install Pack",
                                Some(IconKind::Download),
                                components::BtnVariant::Primary,
                            )
                        } else {
                            (
                                "Install",
                                Some(IconKind::Download),
                                components::BtnVariant::Primary,
                            )
                        };

                        if components::styled_btn(
                            ui,
                            label,
                            icon,
                            variant,
                            can_install,
                            actions_w,
                            components::ACTION_HEIGHT,
                            p,
                            has_icons,
                        )
                        .on_hover_text(blocked.unwrap_or(label))
                        .clicked()
                        {
                            actions.push(UiAction::QuickInstallProject {
                                project_id: hit.project_id.clone(),
                                title: hit.title.clone(),
                                project_type: hit.project_type.clone(),
                            });
                        }
                    },
                );
            },
        );
    });

    if ui.rect_contains_pointer(resp.response.rect) {
        ui.painter().rect_stroke(
            resp.response.rect,
            CornerRadius::same(12),
            Stroke::new(1.0, p.border_strong),
            egui::StrokeKind::Inside,
        );
    }
}
