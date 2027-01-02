//! Library / Home view: clean header, unboxed filter/sort toolbar,
//! and compact instance cards with a single play control.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use egui::{
    Align, CornerRadius, Frame, Layout, Margin, Rect, RichText, ScrollArea, Sense, Stroke,
    StrokeKind, TextureHandle, Ui, vec2,
};

use crate::api::models::Loader;
use crate::db::Instance;
use crate::ui::components;
use crate::ui::icons::{self, IconKind};
use crate::ui::theme::{self, Palette};
use crate::ui::types::{InstanceSort, LoaderChoice, UiAction};

/// UI state for the Library / Home tab and Create Instance modal.
#[derive(Debug, Default)]
pub struct InstancesState {
    pub busy: bool,
    pub items: Vec<Instance>,
    pub running_pids: HashMap<String, u32>,
    pub launching_ids: HashSet<String>,
    pub mc_versions: Vec<String>,
    pub filter_query: String,
    pub loader_filter: Option<LoaderChoice>,
    pub sort: InstanceSort,
    pub create_modal_open: bool,
    pub new_name: String,
    pub new_mc_version: Option<String>,
    pub new_loader: LoaderChoice,
    pub new_loader_versions: Vec<String>,
    pub new_loader_version: Option<String>,
    pub loading_loader_versions: bool,
    pub is_creating: bool,
    pub confirm_delete_id: Option<String>,
}

/// Formats total seconds of playtime into a compact human-readable string.
pub fn format_playtime(seconds: i64) -> String {
    let secs = seconds.max(0);
    let hours = secs / 3600;
    let mins = (secs % 3600) / 60;
    if hours > 0 {
        format!("{hours}h {mins}m")
    } else if mins > 0 {
        format!("{mins}m")
    } else {
        format!("{secs}s")
    }
}

fn short_date(timestamp: &str) -> &str {
    let trimmed = timestamp.trim();
    if trimmed.len() >= 10 {
        &trimmed[..10]
    } else {
        trimmed
    }
}

fn matches_filter(
    instance: &Instance,
    query_lower: &str,
    loader_filter: Option<LoaderChoice>,
) -> bool {
    if let Some(choice) = loader_filter
        && !instance
            .loader
            .eq_ignore_ascii_case(choice.to_loader().as_str())
    {
        return false;
    }

    if query_lower.is_empty() {
        return true;
    }

    instance.name.to_ascii_lowercase().contains(query_lower)
        || instance
            .mc_version
            .to_ascii_lowercase()
            .contains(query_lower)
        || instance.loader.to_ascii_lowercase().contains(query_lower)
        || instance
            .loader_version
            .as_deref()
            .is_some_and(|v| v.to_ascii_lowercase().contains(query_lower))
}

fn compare_recent(
    idx_a: usize,
    a: &Instance,
    idx_b: usize,
    b: &Instance,
    running_pids: &HashMap<String, u32>,
) -> Ordering {
    let run_a = running_pids.contains_key(&a.id);
    let run_b = running_pids.contains_key(&b.id);
    match (run_a, run_b) {
        (true, false) => return Ordering::Less,
        (false, true) => return Ordering::Greater,
        _ => {}
    }
    let last_a = a.last_played_at.as_deref().unwrap_or("");
    let last_b = b.last_played_at.as_deref().unwrap_or("");
    match last_b.cmp(last_a) {
        Ordering::Equal => {}
        other => return other,
    }
    let pt_a = a.playtime_seconds.unwrap_or(0);
    let pt_b = b.playtime_seconds.unwrap_or(0);
    match pt_b.cmp(&pt_a) {
        Ordering::Equal => idx_a.cmp(&idx_b),
        other => other,
    }
}

fn parse_mc_version_parts(version: &str) -> (Vec<u64>, bool, &str) {
    let trimmed = version.trim();
    let (core, is_release) = match trimmed.split_once('-') {
        Some((prefix, _)) => (prefix, false),
        None => (trimmed, true),
    };
    let nums: Vec<u64> = core
        .split('.')
        .filter_map(|seg| seg.parse::<u64>().ok())
        .collect();
    (nums, is_release, trimmed)
}

fn compare_mc_version_desc(a: &str, b: &str) -> Ordering {
    let (nums_a, rel_a, raw_a) = parse_mc_version_parts(a);
    let (nums_b, rel_b, raw_b) = parse_mc_version_parts(b);
    let max_len = nums_a.len().max(nums_b.len());
    for i in 0..max_len {
        let va = nums_a.get(i).copied().unwrap_or(0);
        let vb = nums_b.get(i).copied().unwrap_or(0);
        match vb.cmp(&va) {
            Ordering::Equal => {}
            other => return other,
        }
    }
    match rel_b.cmp(&rel_a) {
        Ordering::Equal => raw_b.cmp(raw_a),
        other => other,
    }
}

fn sort_instances(
    items: &mut [(usize, &Instance)],
    sort: InstanceSort,
    running_pids: &HashMap<String, u32>,
) {
    items.sort_by(|&(idx_a, a), &(idx_b, b)| match sort {
        InstanceSort::Recent => compare_recent(idx_a, a, idx_b, b, running_pids),
        InstanceSort::Name => a
            .name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| idx_a.cmp(&idx_b)),
        InstanceSort::Playtime => b
            .playtime_seconds
            .unwrap_or(0)
            .cmp(&a.playtime_seconds.unwrap_or(0))
            .then_with(|| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
            }),
        InstanceSort::McVersion => {
            compare_mc_version_desc(&a.mc_version, &b.mc_version).then_with(|| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
            })
        }
    });
}

/// Renders the clean Library / Home view.
pub fn show(
    ui: &mut Ui,
    state: &mut InstancesState,
    instance_icons: &HashMap<String, TextureHandle>,
    p: &Palette,
    has_icons: bool,
    actions: &mut Vec<UiAction>,
) {
    ScrollArea::vertical()
        .id_salt("library_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 14.0;

            // Header row: title + count badge on left, New Instance on right
            let header_w = ui.available_width();
            ui.allocate_ui_with_layout(
                vec2(header_w, 44.0),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    ui.label(components::page_heading("Library", p));
                    let count_label = if state.items.len() == 1 {
                        "1 instance".to_string()
                    } else {
                        format!("{} instances", state.items.len())
                    };
                    components::badge(ui, count_label, p.blue);

                    if !state.items.is_empty() {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if components::primary_btn(
                                ui,
                                "New Instance",
                                Some(IconKind::Plus),
                                true,
                                p,
                                has_icons,
                            )
                            .clicked()
                            {
                                actions.push(UiAction::OpenCreateModal);
                            }
                        });
                    }
                },
            );

            if state.items.is_empty() {
                show_empty_state(ui, p, has_icons, actions);
                return;
            }

            // Clean unboxed filter & sort toolbar
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 10.0;

                let row_w = ui.available_width();
                ui.allocate_ui_with_layout(
                    vec2(row_w, components::SEARCH_HEIGHT),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        let max_search = (ui.available_width() - 196.0).max(160.0);
                        let search_w = max_search.min(460.0);
                        components::search_bar(
                            ui,
                            &mut state.filter_query,
                            "Search instances...",
                            search_w,
                            p,
                            has_icons,
                        );

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            egui::ComboBox::from_id_salt("lib_sort_combo")
                                .width(136.0)
                                .selected_text(state.sort.to_string())
                                .show_ui(ui, |ui| {
                                    for &opt in InstanceSort::ALL {
                                        if ui
                                            .selectable_label(state.sort == opt, opt.to_string())
                                            .clicked()
                                        {
                                            state.sort = opt;
                                        }
                                    }
                                });
                            ui.label(components::muted_text("Sort:", 12.0, p));
                        });
                    },
                );

                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                    if components::filter_chip(
                        ui,
                        "All",
                        state.loader_filter.is_none(),
                        p.accent,
                        p,
                    )
                    .clicked()
                    {
                        state.loader_filter = None;
                    }
                    for &choice in LoaderChoice::ALL {
                        let color = theme::loader_color(choice.to_loader().as_str());
                        if components::filter_chip(
                            ui,
                            choice.to_loader().display_name(),
                            state.loader_filter == Some(choice),
                            color,
                            p,
                        )
                        .clicked()
                        {
                            state.loader_filter = Some(choice);
                        }
                    }
                });
            });

            components::h_divider(ui, p);

            // Filter + sort
            let query_lower = state.filter_query.trim().to_ascii_lowercase();
            let mut filtered: Vec<(usize, &Instance)> = state
                .items
                .iter()
                .enumerate()
                .filter(|(_, inst)| matches_filter(inst, &query_lower, state.loader_filter))
                .collect();
            sort_instances(&mut filtered, state.sort, &state.running_pids);

            if filtered.is_empty() {
                components::card_frame(p, false)
                    .inner_margin(Margin::same(32))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.vertical_centered(|ui| {
                            ui.spacing_mut().item_spacing.y = 8.0;
                            icons::icon_widget(ui, IconKind::Search, 24.0, p.text_muted, has_icons);
                            ui.label(components::semibold_text(
                                "No matching instances",
                                15.5,
                                p.text_primary,
                            ));
                            ui.label(components::muted_text(
                                "Try a different search query or clear your loader filter.",
                                12.5,
                                p,
                            ));
                            ui.add_space(4.0);
                            if components::secondary_btn(
                                ui,
                                "Clear Filters",
                                None,
                                true,
                                p,
                                has_icons,
                            )
                            .clicked()
                            {
                                state.filter_query.clear();
                                state.loader_filter = None;
                            }
                        });
                    });
                return;
            }

            // Responsive grid with uniform card widths.
            let avail_w = ui.available_width();
            let spacing = 14.0;
            let cols = (((avail_w + spacing) / (274.0 + spacing)) as usize).clamp(1, 4);
            let card_outer_w = (avail_w - spacing * (cols as f32 - 1.0)) / cols as f32;

            for chunk in filtered.chunks(cols) {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = spacing;
                    for &(_, inst) in chunk {
                        show_instance_card(
                            ui,
                            state,
                            inst,
                            instance_icons.get(&inst.id),
                            card_outer_w,
                            p,
                            has_icons,
                            actions,
                        );
                    }
                });
            }
            ui.add_space(8.0);
        });
}

fn show_empty_state(ui: &mut Ui, p: &Palette, has_icons: bool, actions: &mut Vec<UiAction>) {
    components::card_frame(p, false)
        .inner_margin(Margin::symmetric(32, 48))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.vertical_centered(|ui| {
                ui.spacing_mut().item_spacing.y = 10.0;
                let (tile, _) = ui.allocate_exact_size(vec2(58.0, 58.0), Sense::hover());
                ui.painter()
                    .rect_filled(tile, CornerRadius::same(15), Palette::tint(p.accent, 34));
                icons::paint_icon(
                    ui.painter(),
                    Rect::from_center_size(tile.center(), vec2(34.0, 34.0)),
                    IconKind::BrandMark,
                    p.accent,
                    has_icons,
                );
                ui.label(components::semibold_text(
                    "No instances yet",
                    19.0,
                    p.text_primary,
                ));
                ui.label(components::muted_text(
                    "Create a Vanilla, Fabric, Quilt, NeoForge, or Forge profile to start playing.",
                    13.0,
                    p,
                ));
                ui.add_space(6.0);
                if components::primary_btn(
                    ui,
                    "Create Instance",
                    Some(IconKind::Plus),
                    true,
                    p,
                    has_icons,
                )
                .clicked()
                {
                    actions.push(UiAction::OpenCreateModal);
                }
            });
        });
}

/// The card opens the instance; the separate play control acts from the library.
#[allow(clippy::too_many_arguments)]
fn show_instance_card(
    ui: &mut Ui,
    state: &InstancesState,
    inst: &Instance,
    tex: Option<&TextureHandle>,
    outer_w: f32,
    p: &Palette,
    has_icons: bool,
    actions: &mut Vec<UiAction>,
) {
    let running_pid = state.running_pids.get(&inst.id).copied();
    let is_launching = state.launching_ids.contains(&inst.id);
    let loader_name = Loader::from_str_lossy(&inst.loader).display_name();

    let border_w = if running_pid.is_some() {
        2.0
    } else {
        components::CARD_BORDER_WIDTH
    };
    let pad = 12_i8;
    let inner_w = outer_w - f32::from(pad) * 2.0 - border_w * 2.0;

    let base_bg = if running_pid.is_some() {
        Palette::blend(p.bg_card, p.accent, 0.08)
    } else {
        p.bg_card
    };
    let base_border = if running_pid.is_some() {
        Palette::tint(p.accent, 175)
    } else {
        p.border_subtle
    };

    let card = Frame::new()
        .fill(base_bg)
        .stroke(Stroke::new(border_w, base_border))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::same(pad));

    let play_rect = card.show(ui, |ui| {
        let icon_sz = 62.0;
        let button_size = 42.0;
        let gap = 12.0;
        let text_w = inner_w - icon_sz - button_size - gap * 2.0;

        ui.allocate_ui_with_layout(
            vec2(inner_w, 76.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = gap;

                components::instance_icon(ui, tex, &inst.id, icon_sz, 12);

                // Middle info column
                ui.allocate_ui_with_layout(
                    vec2(text_w, 70.0),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.set_width(text_w);
                        ui.spacing_mut().item_spacing.y = 3.0;

                        ui.add(
                            egui::Label::new(components::semibold_text(
                                &inst.name,
                                17.0,
                                p.text_primary,
                            ))
                            .truncate(),
                        );

                        ui.add(
                            egui::Label::new(components::muted_text(
                                format!("{loader_name} · {}", inst.mc_version),
                                13.0,
                                p,
                            ))
                            .truncate(),
                        );

                        let pt = inst.playtime_seconds.unwrap_or(0).max(0);
                        let meta = if running_pid.is_some() {
                            "Running".to_owned()
                        } else if is_launching {
                            "Launching…".to_string()
                        } else if pt == 0 {
                            "Never played".to_string()
                        } else {
                            format!("{} played", format_playtime(pt))
                        };
                        let meta_color = if running_pid.is_some() || is_launching {
                            p.accent
                        } else {
                            p.text_muted
                        };
                        ui.add(
                            egui::Label::new(RichText::new(meta).size(12.0).color(meta_color))
                                .truncate(),
                        );
                    },
                );

                let play_label = if running_pid.is_some() {
                    "Stop"
                } else if is_launching {
                    "Launching…"
                } else {
                    "Play"
                };
                let blocked = state.busy && running_pid.is_none() && !is_launching;
                let play = ui
                    .add_enabled_ui(!blocked, |ui| {
                        components::circle_play_stop_btn(
                            ui,
                            button_size,
                            running_pid.is_some(),
                            is_launching,
                            p,
                            has_icons,
                        )
                    })
                    .inner
                    .on_hover_text(play_label)
                    .on_disabled_hover_text("Wait for the current operation to finish.");
                if play.clicked() {
                    actions.push(if let Some(pid) = running_pid {
                        UiAction::StopInstance {
                            instance_id: inst.id.clone(),
                            pid,
                        }
                    } else {
                        UiAction::LaunchInstance(inst.id.clone())
                    });
                }
                play.rect
            },
        )
        .inner
    });

    let card_rect = play_rect.response.rect;
    let mut open_rect = card_rect;
    open_rect.max.x = play_rect.inner.left() - 4.0;
    let tooltip = inst
        .last_played_at
        .as_deref()
        .filter(|date| !date.is_empty())
        .map_or_else(
            || inst.name.clone(),
            |date| format!("{}\nLast played: {}", inst.name, short_date(date)),
        );
    let open = ui
        .interact(
            open_rect,
            ui.scope_id().with(("instance_card", &inst.id)),
            Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tooltip);
    if open.clicked() {
        actions.push(UiAction::OpenInstanceDetail(inst.id.clone()));
    }
    if running_pid.is_none() && (open.hovered() || open.has_focus()) {
        ui.painter().rect_stroke(
            card_rect,
            CornerRadius::same(14),
            Stroke::new(1.0, p.border_strong),
            StrokeKind::Inside,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_instance(
        id: &str,
        name: &str,
        mc_version: &str,
        loader: &str,
        last_played_at: Option<&str>,
        playtime_seconds: i64,
    ) -> Instance {
        Instance {
            id: id.to_string(),
            name: name.to_string(),
            mc_version: mc_version.to_string(),
            loader: loader.to_string(),
            loader_version: Some("0.16.9".to_string()),
            path: format!("/tmp/{id}"),
            playtime_seconds: Some(playtime_seconds),
            last_played_at: last_played_at.map(str::to_string),
            created_at: None,
            icon_path: None,
            linked_project_id: None,
            linked_version_id: None,
            override_java_path: None,
            override_max_memory_mb: None,
            override_jvm_args: None,
            hook_pre_launch: None,
            hook_wrapper: None,
            hook_post_exit: None,
        }
    }

    #[test]
    fn format_playtime_handles_seconds_minutes_hours() {
        assert_eq!(format_playtime(0), "0s");
        assert_eq!(format_playtime(45), "45s");
        assert_eq!(format_playtime(125), "2m");
        assert_eq!(format_playtime(3665), "1h 1m");
    }

    #[test]
    fn sort_recent_name_playtime_and_mc_version() {
        let a = sample_instance("a", "Zeta", "1.20.4", "fabric", Some("2026-01-01"), 500);
        let b = sample_instance("b", "alpha", "26.4.1", "neoforge", Some("2026-03-01"), 120);
        let c = sample_instance("c", "Mid", "1.21.4", "quilt", Some("2026-02-01"), 900);
        let items = [a, b, c];
        let mut running = HashMap::new();
        running.insert("a".to_string(), 42);

        let mut v: Vec<(usize, &Instance)> = items.iter().enumerate().collect();
        sort_instances(&mut v, InstanceSort::Recent, &running);
        assert_eq!(
            v.iter().map(|(_, i)| i.id.as_str()).collect::<Vec<_>>(),
            vec!["a", "b", "c"]
        );

        sort_instances(&mut v, InstanceSort::Name, &running);
        assert_eq!(
            v.iter().map(|(_, i)| i.id.as_str()).collect::<Vec<_>>(),
            vec!["b", "c", "a"]
        );

        sort_instances(&mut v, InstanceSort::Playtime, &running);
        assert_eq!(
            v.iter().map(|(_, i)| i.id.as_str()).collect::<Vec<_>>(),
            vec!["c", "a", "b"]
        );

        sort_instances(&mut v, InstanceSort::McVersion, &running);
        assert_eq!(
            v.iter().map(|(_, i)| i.id.as_str()).collect::<Vec<_>>(),
            vec!["b", "c", "a"]
        );
    }
}
