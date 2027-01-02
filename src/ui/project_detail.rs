//! Modrinth Project Detail view with rich Markdown description, external links,
//! release channel filter pills, and one-click version installation.

use std::collections::{HashMap, HashSet};

use egui::{Align, Layout, Margin, RichText, ScrollArea, TextureHandle, Ui, vec2};

use crate::api::{ProjectDetail, ProjectVersion};
use crate::ui::components;
use crate::ui::helpers::{format_compact_count, format_project_type};
use crate::ui::icons::{self, IconKind};
use crate::ui::theme::{self, Palette};
use crate::ui::types::{ProjectDetailSubTab, Tab, UiAction, VersionChannelFilter};

/// UI state for the Project Detail page.
#[derive(Debug, Default)]
pub struct ProjectDetailState {
    pub locks: super::locks::Locks,
    pub project_id: String,
    pub detail: Option<ProjectDetail>,
    pub versions: Vec<ProjectVersion>,
    pub sub_tab: ProjectDetailSubTab,
    pub version_channel: VersionChannelFilter,
    pub is_loading: bool,
    pub error: Option<String>,
    pub installing_version_id: Option<String>,
}

/// Renders the Project Detail page.
#[allow(clippy::too_many_arguments)]
pub fn show(
    ui: &mut Ui,
    state: &mut ProjectDetailState,
    target_instance_name: Option<&str>,
    icon_cache: &HashMap<String, TextureHandle>,
    installed_version_ids: &HashSet<String>,
    is_project_installed: bool,
    shimmer_phase: f32,
    p: &Palette,
    has_icons: bool,
    actions: &mut Vec<UiAction>,
) {
    ui.spacing_mut().item_spacing.y = 12.0;

    // Top bar
    ui.horizontal(|ui| {
        if components::secondary_btn(
            ui,
            "Back to Discover",
            Some(IconKind::ChevronLeft),
            true,
            p,
            has_icons,
        )
        .clicked()
        {
            actions.push(UiAction::Navigate(Tab::Search));
        }
        match target_instance_name {
            Some(name) => components::status_pill(ui, &format!("Target: {name}"), p.accent),
            None => components::badge(ui, "No target instance selected", p.amber),
        };
        if is_project_installed {
            components::status_pill(ui, "Installed", p.accent);
        }
    });

    if state.is_loading {
        components::card_frame(p, false)
            .inner_margin(Margin::same(18))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    components::shimmer_box(ui, vec2(74.0, 74.0), 14, shimmer_phase, p);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 8.0;
                        components::shimmer_box(ui, vec2(260.0, 22.0), 6, shimmer_phase, p);
                        components::shimmer_box(ui, vec2(380.0, 14.0), 5, shimmer_phase, p);
                        components::shimmer_box(ui, vec2(180.0, 18.0), 9, shimmer_phase, p);
                    });
                });
            });
        return;
    }

    if let Some(err) = &state.error {
        components::card_frame(p, false).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new(format!("Error: {err}"))
                    .size(13.5)
                    .color(p.danger_hover),
            );
        });
        return;
    }

    let Some(detail) = state.detail.clone() else {
        components::card_frame(p, false).show(ui, |ui| {
            ui.label(components::muted_text("No project loaded.", 13.0, p));
        });
        return;
    };

    let type_color = theme::project_type_color(&detail.project_type, p);
    let tex = detail.icon_url.as_deref().and_then(|u| icon_cache.get(u));
    let is_modpack = detail.project_type.eq_ignore_ascii_case("modpack");
    let blocked = state.locks.install(is_modpack);
    let can_install_any = blocked.is_none() && (is_modpack || target_instance_name.is_some());

    // Hero Card
    components::card_frame(p, false)
        .inner_margin(Margin::same(16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 16.0;
                components::rounded_icon(ui, tex, IconKind::Cube, type_color, 72.0, 14);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 5.0;
                    ui.set_max_width((ui.available_width() - 160.0).max(160.0));
                    ui.horizontal(|ui| {
                        ui.label(components::semibold_text(
                            &detail.title,
                            22.0,
                            p.text_primary,
                        ));
                        components::badge(
                            ui,
                            format_project_type(&detail.project_type),
                            type_color,
                        );
                    });
                    ui.label(
                        RichText::new(&detail.description)
                            .size(13.0)
                            .color(p.text_secondary),
                    );
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(8.0, 4.0);
                        icons::icon_widget(ui, IconKind::Download, 14.0, p.text_muted, has_icons);
                        ui.label(components::muted_text(
                            format!("{} downloads", format_compact_count(detail.downloads)),
                            12.0,
                            p,
                        ));
                        icons::icon_widget(ui, IconKind::Heart, 14.0, p.text_muted, has_icons);
                        ui.label(components::muted_text(
                            format!("{} followers", format_compact_count(detail.followers)),
                            12.0,
                            p,
                        ));
                        if let Some(lic) = detail.license.as_ref() {
                            let lic_label = if !lic.id.trim().is_empty() {
                                lic.id.as_str()
                            } else {
                                lic.name.as_str()
                            };
                            if !lic_label.is_empty() {
                                components::badge(ui, lic_label, p.text_secondary);
                            }
                        }
                        if let Some(cs) = detail.client_side.as_deref().filter(|s| !s.is_empty()) {
                            components::badge(ui, format!("Client: {cs}"), p.blue);
                        }
                        if let Some(ss) = detail.server_side.as_deref().filter(|s| !s.is_empty()) {
                            components::badge(ui, format!("Server: {ss}"), p.purple);
                        }
                    });
                });

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if let Some(latest) = state.versions.first() {
                        let already = !is_modpack && installed_version_ids.contains(&latest.id);
                        let busy = state.installing_version_id.as_ref() == Some(&latest.id);
                        if components::styled_btn(
                            ui,
                            if already {
                                "Installed"
                            } else if busy {
                                "Installing..."
                            } else {
                                "Install Latest"
                            },
                            Some(if already {
                                IconKind::Check
                            } else {
                                IconKind::Download
                            }),
                            components::BtnVariant::Primary,
                            !already && !busy && can_install_any,
                            150.0,
                            components::ACTION_HEIGHT,
                            p,
                            has_icons,
                        )
                        .on_hover_text(blocked.unwrap_or("Install latest version"))
                        .clicked()
                        {
                            actions.push(UiAction::InstallProjectVersion {
                                project_type: detail.project_type.clone(),
                                version: Box::new(latest.clone()),
                            });
                        }
                    }
                });
            });

            // External links row
            let links: Vec<(&str, &str)> = [
                ("Source", detail.source_url.as_deref()),
                ("Issues", detail.issues_url.as_deref()),
                ("Wiki", detail.wiki_url.as_deref()),
                ("Discord", detail.discord_url.as_deref()),
            ]
            .into_iter()
            .filter_map(|(l, u)| u.filter(|s| !s.trim().is_empty()).map(|url| (l, url)))
            .collect();

            if !links.is_empty() {
                ui.add_space(6.0);
                components::h_divider(ui, p);
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(8.0, 4.0);
                    for (label, url) in links {
                        if components::styled_btn(
                            ui,
                            label,
                            Some(IconKind::ExternalLink),
                            components::BtnVariant::Secondary,
                            true,
                            0.0,
                            26.0,
                            p,
                            has_icons,
                        )
                        .clicked()
                        {
                            actions.push(UiAction::OpenUrl(url.to_string()));
                        }
                    }
                });
            }
        });

    // Sub-tabs
    ui.horizontal(|ui| {
        if components::pill_tab(
            ui,
            "Description",
            state.sub_tab == ProjectDetailSubTab::Overview,
            p,
        )
        .clicked()
        {
            state.sub_tab = ProjectDetailSubTab::Overview;
        }
        if components::pill_tab(
            ui,
            &format!("Versions ({})", state.versions.len()),
            state.sub_tab == ProjectDetailSubTab::Versions,
            p,
        )
        .clicked()
        {
            state.sub_tab = ProjectDetailSubTab::Versions;
        }
    });

    ScrollArea::vertical()
        .id_salt("project_detail_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 12.0;
            match state.sub_tab {
                ProjectDetailSubTab::Overview => show_overview(ui, &detail, p),
                ProjectDetailSubTab::Versions => {
                    show_versions(
                        ui,
                        state,
                        &detail,
                        installed_version_ids,
                        is_modpack,
                        can_install_any,
                        p,
                        has_icons,
                        actions,
                    );
                }
            }
            ui.add_space(8.0);
        });
}

fn show_overview(ui: &mut Ui, detail: &ProjectDetail, p: &Palette) {
    components::card_frame(p, false)
        .inner_margin(Margin::same(16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::render_markdown(ui, &detail.body, p);
        });

    if !detail.loaders.is_empty()
        || !detail.game_versions.is_empty()
        || !detail.categories.is_empty()
    {
        components::card_frame(p, false)
            .inner_margin(Margin::same(14))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 8.0;
                if !detail.categories.is_empty() {
                    ui.label(components::muted_text("Categories", 11.5, p));
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(6.0, 5.0);
                        for cat in &detail.categories {
                            components::badge(ui, cat, p.text_secondary);
                        }
                    });
                }
                if !detail.loaders.is_empty() {
                    ui.label(components::muted_text("Supported Loaders", 11.5, p));
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(6.0, 5.0);
                        for ld in &detail.loaders {
                            components::badge(ui, ld, theme::loader_color(ld));
                        }
                    });
                }
                if !detail.game_versions.is_empty() {
                    ui.label(components::muted_text("Minecraft Versions", 11.5, p));
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(6.0, 5.0);
                        for gv in detail.game_versions.iter().rev().take(24) {
                            components::badge(ui, gv, p.blue);
                        }
                    });
                }
            });
    }
}

#[allow(clippy::too_many_arguments)]
fn show_versions(
    ui: &mut Ui,
    state: &mut ProjectDetailState,
    detail: &ProjectDetail,
    installed_version_ids: &HashSet<String>,
    is_modpack: bool,
    can_install_any: bool,
    p: &Palette,
    has_icons: bool,
    actions: &mut Vec<UiAction>,
) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
        for &ch in VersionChannelFilter::ALL {
            let color = match ch {
                VersionChannelFilter::All => p.accent,
                VersionChannelFilter::Release => p.accent,
                VersionChannelFilter::Beta => p.amber,
                VersionChannelFilter::Alpha => p.orange,
            };
            if components::filter_chip(ui, &ch.to_string(), state.version_channel == ch, color, p)
                .clicked()
            {
                state.version_channel = ch;
            }
        }
    });

    let filtered: Vec<&ProjectVersion> = state
        .versions
        .iter()
        .filter(|v| match state.version_channel {
            VersionChannelFilter::All => true,
            VersionChannelFilter::Release => v.version_type.eq_ignore_ascii_case("release"),
            VersionChannelFilter::Beta => v.version_type.eq_ignore_ascii_case("beta"),
            VersionChannelFilter::Alpha => v.version_type.eq_ignore_ascii_case("alpha"),
        })
        .collect();

    if filtered.is_empty() {
        components::card_frame(p, false).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(components::muted_text(
                "No compatible versions match this channel.",
                13.0,
                p,
            ));
        });
        return;
    }

    for version in filtered {
        let filename = version
            .primary_file()
            .map(|f| f.filename.as_str())
            .unwrap_or("(no file)");
        let installing_this = state.installing_version_id.as_deref() == Some(version.id.as_str());
        let version_installed = !is_modpack && installed_version_ids.contains(&version.id);
        let can_press =
            !version_installed && can_install_any && state.installing_version_id.is_none();
        let ver_color = match version.version_type.as_str() {
            "release" => p.accent,
            "beta" => p.amber,
            "alpha" => p.orange,
            _ => p.text_muted,
        };
        let pub_date = if version.date_published.len() >= 10 {
            &version.date_published[..10]
        } else {
            version.date_published.as_str()
        };

        components::card_frame(p, false)
            .inner_margin(Margin::symmetric(12, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 3.0;
                        ui.horizontal(|ui| {
                            ui.label(components::semibold_text(
                                &version.version_number,
                                14.0,
                                p.text_primary,
                            ));
                            components::badge(ui, &version.version_type, ver_color);
                            if !pub_date.is_empty() {
                                ui.label(components::muted_text(pub_date, 11.0, p));
                            }
                            ui.label(components::muted_text(
                                format!("{} downloads", format_compact_count(version.downloads)),
                                11.0,
                                p,
                            ));
                        });
                        ui.label(components::muted_text(
                            format!(
                                "MC: {}  ·  Loaders: {}",
                                version.game_versions.join(", "),
                                version.loaders.join(", ")
                            ),
                            11.5,
                            p,
                        ));
                        ui.label(components::muted_text(filename, 11.0, p));
                    });

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let (label, icon, variant) = if version_installed {
                            (
                                "Installed",
                                Some(IconKind::Check),
                                components::BtnVariant::Secondary,
                            )
                        } else if installing_this {
                            (
                                "Installing...",
                                Some(IconKind::Refresh),
                                components::BtnVariant::Secondary,
                            )
                        } else {
                            (
                                "Install",
                                Some(IconKind::Download),
                                components::BtnVariant::Primary,
                            )
                        };
                        if components::styled_btn(
                            ui, label, icon, variant, can_press, 132.0, 30.0, p, has_icons,
                        )
                        .on_hover_text(state.locks.install(is_modpack).unwrap_or(label))
                        .clicked()
                        {
                            actions.push(UiAction::InstallProjectVersion {
                                project_type: detail.project_type.clone(),
                                version: Box::new(version.clone()),
                            });
                        }
                    });
                });
            });
    }
}
