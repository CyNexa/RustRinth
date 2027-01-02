//! Instance Detail view with Content management, virtualized color-coded Logs console,
//! and Settings (identity, icon, repair, version/loader, RAM slider, hooks).

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;

use egui::{
    Align, Color32, CornerRadius, FontFamily, FontId, Frame, Layout, Margin, RichText, ScrollArea,
    Stroke, TextEdit, TextureHandle, Ui, vec2,
};

use crate::api::ProjectVersion;
use crate::api::models::Loader;
use crate::db::{Instance, InstanceProject};
use crate::ui::components;
use crate::ui::helpers::format_project_type;
use crate::ui::icons::{self, IconKind};
use crate::ui::instances::format_playtime;
use crate::ui::theme::{self, Palette};
use crate::ui::types::{
    ContentTypeFilter, DetailSubTab, InstalledMetadata, LoaderChoice, LogLevelFilter, Tab, UiAction,
};

/// Maximum number of log lines retained in memory for the Logs sub-tab.
pub const MAX_LOG_LINES: usize = 1_000;

/// UI state for the Instance Detail view.
#[derive(Debug, Default)]
pub struct InstanceDetailState {
    pub locks: super::locks::Locks,
    pub instance_id: String,
    pub sub_tab: DetailSubTab,
    pub projects: Vec<InstanceProject>,
    pub loading_projects: bool,
    pub content_filter: String,
    pub content_type_filter: ContentTypeFilter,
    /// Map of lowercase SHA-1 hash -> newer compatible Modrinth version.
    pub updates_by_hash: HashMap<String, ProjectVersion>,
    pub checking_updates: bool,
    /// Bounded live stdout/stderr log buffer (max 1,000 lines).
    pub logs: VecDeque<String>,
    pub log_filter: String,
    pub log_level_filter: LogLevelFilter,
    /// Cached indices into `self.logs` matching active filter/level for `O(visible)` virtualized scrolling.
    filtered_log_indices: Vec<usize>,
    pub crash_report: Option<PathBuf>,
    // Profile identity
    pub edit_name: String,
    // Version & loader editing fields
    pub edit_mc_version: Option<String>,
    pub edit_loader: LoaderChoice,
    pub edit_loader_version: Option<String>,
    pub edit_loader_versions: Vec<String>,
    pub loading_edit_loader_versions: bool,
    // Overrides form fields
    pub override_java_path: String,
    pub override_max_memory_mb: Option<u32>,
    pub override_jvm_args: String,
    pub hook_pre_launch: String,
    pub hook_wrapper: String,
    pub hook_post_exit: String,
}

fn line_matches_level(line: &str, level: LogLevelFilter) -> bool {
    if level == LogLevelFilter::All {
        return true;
    }
    let up = line.to_ascii_uppercase();
    match level {
        LogLevelFilter::All => true,
        LogLevelFilter::Info => {
            up.contains("/INFO") || up.contains("[INFO]") || up.contains("[STATUS]")
        }
        LogLevelFilter::Warn => {
            up.contains("/WARN") || up.contains("[WARN]") || up.contains("WARNING")
        }
        LogLevelFilter::Error => {
            up.contains("/ERROR")
                || up.contains("/FATAL")
                || up.contains("[ERROR]")
                || up.contains("EXCEPTION")
        }
    }
}

fn log_line_color(line: &str, p: &Palette) -> Color32 {
    let up = line.to_ascii_uppercase();
    if up.contains("/ERROR")
        || up.contains("/FATAL")
        || up.contains("[ERROR]")
        || up.contains("EXCEPTION")
    {
        p.danger_hover
    } else if up.contains("/WARN") || up.contains("[WARN]") {
        p.amber
    } else if up.contains("[RUSTRINTH]") || up.contains("[STATUS]") {
        p.accent
    } else {
        p.text_secondary
    }
}

impl InstanceDetailState {
    pub fn load_overrides_from(&mut self, instance: &Instance) {
        self.edit_name = instance.name.clone();
        self.edit_mc_version = Some(instance.mc_version.clone());
        self.edit_loader = LoaderChoice::from_loader(Loader::from_str_lossy(&instance.loader));
        self.edit_loader_version = instance
            .loader_version
            .clone()
            .filter(|v| !v.trim().is_empty());
        self.edit_loader_versions.clear();
        self.loading_edit_loader_versions = false;

        self.override_java_path = instance.override_java_path.clone().unwrap_or_default();
        self.override_max_memory_mb = instance
            .override_max_memory_mb
            .and_then(|m| u32::try_from(m).ok())
            .filter(|m| *m > 0);
        self.override_jvm_args = instance.override_jvm_args.clone().unwrap_or_default();
        self.hook_pre_launch = instance.hook_pre_launch.clone().unwrap_or_default();
        self.hook_wrapper = instance.hook_wrapper.clone().unwrap_or_default();
        self.hook_post_exit = instance.hook_post_exit.clone().unwrap_or_default();
    }

    /// Recomputes `filtered_log_indices` from active text and severity filters.
    pub fn rebuild_filtered_logs(&mut self) {
        self.filtered_log_indices.clear();
        let needle = self.log_filter.trim().to_ascii_lowercase();
        for (idx, line) in self.logs.iter().enumerate() {
            if !line_matches_level(line, self.log_level_filter) {
                continue;
            }
            if !needle.is_empty() && !line.to_ascii_lowercase().contains(&needle) {
                continue;
            }
            self.filtered_log_indices.push(idx);
        }
    }

    /// Appends a log line while keeping at most [`MAX_LOG_LINES`] entries.
    pub fn push_log(&mut self, line: String) {
        let evicted = if self.logs.len() >= MAX_LOG_LINES {
            self.logs.pop_front();
            true
        } else {
            false
        };
        let matches = line_matches_level(&line, self.log_level_filter) && {
            let needle = self.log_filter.trim().to_ascii_lowercase();
            needle.is_empty() || line.to_ascii_lowercase().contains(&needle)
        };
        self.logs.push_back(line);
        if evicted {
            self.rebuild_filtered_logs();
        } else if matches {
            self.filtered_log_indices.push(self.logs.len() - 1);
        }
    }

    /// Replaces the current log buffer (e.g., when switching back to a running instance).
    pub fn set_logs(&mut self, logs: VecDeque<String>) {
        self.logs = logs;
        while self.logs.len() > MAX_LOG_LINES {
            self.logs.pop_front();
        }
        self.rebuild_filtered_logs();
    }

    /// Clears retained logs and releases spare capacity.
    pub fn clear_logs(&mut self) {
        self.logs.clear();
        self.logs.shrink_to_fit();
        self.filtered_log_indices.clear();
        self.filtered_log_indices.shrink_to_fit();
        self.crash_report = None;
    }

    #[cfg(test)]
    pub fn filtered_log_len(&self) -> usize {
        self.filtered_log_indices.len()
    }
}

/// Renders the Instance Detail page.
#[allow(clippy::too_many_arguments)]
pub fn show(
    ui: &mut Ui,
    state: &mut InstanceDetailState,
    instance: Option<&Instance>,
    instance_icon: Option<&TextureHandle>,
    installed_metadata: &InstalledMetadata,
    icon_cache: &HashMap<String, TextureHandle>,
    running_pid: Option<u32>,
    is_launching: bool,
    mc_versions: &[String],
    default_max_memory_mb: u32,
    p: &Palette,
    has_icons: bool,
    actions: &mut Vec<UiAction>,
) {
    let Some(instance) = instance else {
        ui.vertical(|ui| {
            ui.label(components::page_heading("Instance not found", p));
            if components::secondary_btn(
                ui,
                "Back to Library",
                Some(IconKind::ChevronLeft),
                true,
                p,
                has_icons,
            )
            .clicked()
            {
                actions.push(UiAction::Navigate(Tab::Instances));
            }
        });
        return;
    };

    ui.spacing_mut().item_spacing.y = 12.0;

    ui.horizontal(|ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.x = 12.0;
        components::instance_icon(ui, instance_icon, &instance.id, 64.0, 14);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 5.0;
            ui.set_max_width((ui.available_width() - 238.0).max(120.0));
            ui.add(
                egui::Label::new(components::semibold_text(
                    &instance.name,
                    28.0,
                    p.text_primary,
                ))
                .truncate(),
            )
            .on_hover_text(&instance.name);
            let loader = Loader::from_str_lossy(&instance.loader).display_name();
            let playtime = instance.playtime_seconds.unwrap_or(0);
            let played = if playtime > 0 {
                format!("{} played", format_playtime(playtime))
            } else {
                "Never played".into()
            };
            let info = format!("{loader} {} · {played}", instance.mc_version);
            ui.add(egui::Label::new(components::muted_text(&info, 14.0, p)).truncate())
                .on_hover_text(info);
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if components::icon_btn(
                ui,
                IconKind::Trash,
                32.0,
                true,
                !state.locks.playing && !state.locks.busy,
                state
                    .locks
                    .reason(state.locks.playing)
                    .unwrap_or("Delete instance"),
                p,
                has_icons,
            )
            .clicked()
            {
                actions.push(UiAction::ConfirmDeleteModal(instance.id.clone()));
            }
            if components::icon_btn(
                ui,
                IconKind::Folder,
                36.0,
                false,
                true,
                "Open instance folder",
                p,
                has_icons,
            )
            .clicked()
            {
                actions.push(UiAction::OpenPath(PathBuf::from(&instance.path)));
            }
            if let Some(pid) = running_pid {
                if components::danger_btn(ui, "Stop", Some(IconKind::Stop), true, p, has_icons)
                    .clicked()
                {
                    actions.push(UiAction::StopInstance {
                        instance_id: instance.id.clone(),
                        pid,
                    });
                }
            } else if is_launching {
                components::secondary_btn(
                    ui,
                    "Launching...",
                    Some(IconKind::Refresh),
                    false,
                    p,
                    has_icons,
                );
            } else if components::primary_btn(
                ui,
                "Play",
                Some(IconKind::Play),
                !state.locks.busy,
                p,
                has_icons,
            )
            .on_hover_text(state.locks.reason(false).unwrap_or("Play"))
            .clicked()
            {
                actions.push(UiAction::LaunchInstance(instance.id.clone()));
            }
        });
    });
    components::h_divider(ui, p);

    // Sub-tabs
    ui.horizontal(|ui| {
        let content_label = format!("Content ({})", state.projects.len());
        if components::pill_tab(
            ui,
            &content_label,
            state.sub_tab == DetailSubTab::Content,
            p,
        )
        .clicked()
        {
            state.sub_tab = DetailSubTab::Content;
        }
        let logs_label = if state.logs.is_empty() {
            "Logs".to_string()
        } else {
            format!("Logs ({})", state.logs.len())
        };
        if components::pill_tab(ui, &logs_label, state.sub_tab == DetailSubTab::Logs, p).clicked() {
            state.sub_tab = DetailSubTab::Logs;
        }
        if components::pill_tab(ui, "Settings", state.sub_tab == DetailSubTab::Settings, p)
            .clicked()
        {
            state.sub_tab = DetailSubTab::Settings;
        }
        if state.locks.detail_running {
            components::badge(ui, "Read only", p.amber)
                .on_hover_text("Stop Minecraft to edit this instance.");
        }
    });

    match state.sub_tab {
        DetailSubTab::Content => show_content_tab(
            ui,
            state,
            &instance.id,
            installed_metadata,
            icon_cache,
            p,
            has_icons,
            actions,
        ),
        DetailSubTab::Logs => show_logs_tab(ui, state, instance, p, has_icons, actions),
        DetailSubTab::Settings => {
            show_settings_tab(
                ui,
                state,
                instance,
                instance_icon,
                mc_versions,
                default_max_memory_mb,
                p,
                has_icons,
                actions,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn show_content_tab(
    ui: &mut Ui,
    state: &mut InstanceDetailState,
    instance_id: &str,
    metadata: &InstalledMetadata,
    icon_cache: &HashMap<String, TextureHandle>,
    p: &Palette,
    has_icons: bool,
    actions: &mut Vec<UiAction>,
) {
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if components::primary_btn(
                ui,
                "Add content",
                Some(IconKind::Plus),
                !state.locks.detail_running,
                p,
                has_icons,
            )
            .on_hover_text(if state.locks.detail_running {
                "Stop Minecraft to add content."
            } else {
                "Browse content"
            })
            .clicked()
            {
                actions.push(UiAction::BrowseForInstance(instance_id.to_owned()));
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                for &kind in ContentTypeFilter::ALL {
                    if components::filter_chip(
                        ui,
                        &kind.to_string(),
                        state.content_type_filter == kind,
                        p.accent,
                        p,
                    )
                    .clicked()
                    {
                        state.content_type_filter = kind;
                    }
                }
            });
        });
    });

    ui.horizontal_wrapped(|ui| {
        let update_count = state.updates_by_hash.len();
        let reserved = if update_count > 0 { 216.0 } else { 48.0 };
        components::search_bar(
            ui,
            &mut state.content_filter,
            "Filter installed content…",
            (ui.available_width() - reserved).max(150.0),
            p,
            has_icons,
        );
        if components::icon_btn(
            ui,
            IconKind::Refresh,
            components::ACTION_HEIGHT,
            false,
            !state.checking_updates && !state.projects.is_empty(),
            if state.checking_updates {
                "Checking for updates…"
            } else {
                "Check for updates"
            },
            p,
            has_icons,
        )
        .clicked()
        {
            actions.push(UiAction::CheckContentUpdates);
        }
        if update_count > 0
            && components::secondary_btn(
                ui,
                &format!("Update all ({update_count})"),
                Some(IconKind::Download),
                state.locks.reason(state.locks.detail_running).is_none(),
                p,
                has_icons,
            )
            .clicked()
        {
            actions.push(UiAction::UpdateAllInstalledProjects);
        }
    });

    let filter = state.content_filter.trim().to_lowercase();
    let rows: Vec<_> = state
        .projects
        .iter()
        .filter(|row| {
            let kind = row.project_type.to_ascii_lowercase();
            let matches_type = match state.content_type_filter {
                ContentTypeFilter::All => true,
                ContentTypeFilter::Mod => kind == "mod",
                ContentTypeFilter::ResourcePack => {
                    matches!(kind.as_str(), "resourcepack" | "resource_pack")
                }
                ContentTypeFilter::Shader => matches!(kind.as_str(), "shader" | "shaderpack"),
            };
            let project = metadata
                .projects
                .get(&row.modrinth_project_id)
                .and_then(Option::as_ref);
            matches_type
                && (filter.is_empty()
                    || row.file_name.to_lowercase().contains(&filter)
                    || project.is_some_and(|project| {
                        project.title.to_lowercase().contains(&filter)
                            || project.creator.as_ref().is_some_and(|creator| {
                                creator.username.to_lowercase().contains(&filter)
                            })
                    }))
        })
        .collect();

    let frame = components::card_frame(p, false).inner_margin(Margin::symmetric(12, 0));
    frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        if rows.is_empty() {
            ui.add_space(22.0);
            ui.vertical_centered(|ui| {
                let message = if state.loading_projects {
                    "Loading installed content…"
                } else if state.projects.is_empty() {
                    "No installed content yet."
                } else {
                    "No installed items match your filters."
                };
                ui.label(components::muted_text(message, 14.0, p));
            });
            ui.add_space(22.0);
            return;
        }

        const ACTIONS_WIDTH: f32 = 86.0;
        const COLUMN_GAP: f32 = 14.0;
        const ROW_HEIGHT: f32 = 64.0;
        ui.spacing_mut().item_spacing.y = 0.0;
        let width = ui.available_width();
        let version_width = (width * 0.36).max(115.0);
        let project_width = width - version_width - ACTIONS_WIDTH - 2.0 * COLUMN_GAP;
        ui.allocate_ui_with_layout(
            vec2(width, 40.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = COLUMN_GAP;
                for (label, width) in [
                    ("Project", project_width),
                    ("Version", version_width),
                    ("Actions", ACTIONS_WIDTH),
                ] {
                    ui.allocate_ui_with_layout(
                        vec2(width, 20.0),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.set_width(width);
                            ui.label(components::semibold_text(label, 13.0, p.text_secondary));
                        },
                    );
                }
            },
        );

        ScrollArea::vertical()
            .id_salt((
                "instance_content_scroll",
                instance_id,
                state.content_type_filter.to_string(),
            ))
            .auto_shrink([false, false])
            .show_rows(ui, ROW_HEIGHT, rows.len(), |ui, range| {
                let mut icon_ids = Vec::new();
                for row in &rows[range] {
                    let project_id = &row.modrinth_project_id;
                    if !project_id.is_empty() {
                        icon_ids.push(project_id.clone());
                    }
                    let project = metadata.projects.get(project_id).and_then(Option::as_ref);
                    let icon = project
                        .and_then(|project| project.icon_url.as_ref())
                        .and_then(|url| icon_cache.get(url));
                    let creator = project.and_then(|project| project.creator.as_ref());
                    let version = metadata
                        .versions
                        .get(&row.modrinth_version_id)
                        .and_then(Option::as_deref);
                    let title = project.map_or(row.file_name.as_str(), |project| &project.title);
                    let color = if row.enabled {
                        p.text_primary
                    } else {
                        p.text_muted
                    };
                    ui.push_id(row.id, |ui| {
                        let row_ui = ui.allocate_ui_with_layout(
                            vec2(width, ROW_HEIGHT),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.spacing_mut().item_spacing.x = COLUMN_GAP;
                                ui.allocate_ui_with_layout(
                                    vec2(project_width, 42.0),
                                    Layout::left_to_right(Align::Center),
                                    |ui| {
                                        ui.set_width(project_width);
                                        ui.spacing_mut().item_spacing.x = 10.0;
                                        components::rounded_icon(
                                            ui,
                                            icon,
                                            IconKind::Cube,
                                            theme::project_type_color(&row.project_type, p),
                                            42.0,
                                            9,
                                        );
                                        ui.vertical(|ui| {
                                            ui.spacing_mut().item_spacing.y = 2.0;
                                            if project_id.is_empty() {
                                                ui.add(
                                                    egui::Label::new(components::semibold_text(
                                                        title, 15.0, color,
                                                    ))
                                                    .truncate(),
                                                )
                                                .on_hover_text(title);
                                            } else if components::link_label(ui, title, color, 15.0)
                                                .on_hover_text(title)
                                                .clicked()
                                            {
                                                actions.push(UiAction::OpenProjectDetail(
                                                    project_id.clone(),
                                                ));
                                            }
                                            if let Some(creator) = creator {
                                                let avatar = creator
                                                    .avatar_url
                                                    .as_ref()
                                                    .and_then(|url| icon_cache.get(url));
                                                ui.horizontal(|ui| {
                                                    ui.spacing_mut().item_spacing.x = 5.0;
                                                    ui.spacing_mut().interact_size.y = 18.0;
                                                    components::rounded_icon(
                                                        ui,
                                                        avatar,
                                                        IconKind::User,
                                                        p.text_muted,
                                                        18.0,
                                                        9,
                                                    );
                                                    ui.add(
                                                        egui::Label::new(components::muted_text(
                                                            &creator.username,
                                                            12.5,
                                                            p,
                                                        ))
                                                        .truncate(),
                                                    )
                                                    .on_hover_text(&creator.username);
                                                });
                                            } else {
                                                ui.label(components::muted_text(
                                                    format_project_type(&row.project_type),
                                                    12.0,
                                                    p,
                                                ));
                                            }
                                        });
                                    },
                                );
                                ui.allocate_ui_with_layout(
                                    vec2(version_width, 38.0),
                                    Layout::top_down(Align::Min),
                                    |ui| {
                                        ui.set_width(version_width);
                                        ui.spacing_mut().item_spacing.y = 2.0;
                                        if let Some(version) = version {
                                            ui.add(
                                                egui::Label::new(components::semibold_text(
                                                    version, 14.0, color,
                                                ))
                                                .truncate(),
                                            )
                                            .on_hover_text(version);
                                        }
                                        if project.is_some() {
                                            ui.add(
                                                egui::Label::new(components::muted_text(
                                                    &row.file_name,
                                                    12.5,
                                                    p,
                                                ))
                                                .truncate(),
                                            )
                                            .on_hover_text(&row.file_name);
                                        } else if version.is_none() {
                                            ui.label(components::muted_text("—", 12.5, p));
                                        }
                                    },
                                );
                                ui.spacing_mut().item_spacing.x = 8.0;
                                if let Some(reason) = state.locks.reason(state.locks.detail_running)
                                {
                                    ui.disable();
                                    ui.response().on_disabled_hover_text(reason);
                                }
                                let mut enabled = row.enabled;
                                if components::toggle_switch(ui, &mut enabled, p)
                                    .on_hover_text(if row.enabled {
                                        "Disable item"
                                    } else {
                                        "Enable item"
                                    })
                                    .changed()
                                {
                                    actions.push(UiAction::ToggleProjectEnabled {
                                        project_row_id: row.id,
                                        enabled,
                                    });
                                }
                                if components::icon_btn(
                                    ui,
                                    IconKind::Trash,
                                    30.0,
                                    true,
                                    true,
                                    "Remove item",
                                    p,
                                    has_icons,
                                )
                                .clicked()
                                {
                                    actions.push(UiAction::ConfirmRemoval(
                                        super::types::Removal::Project(row.id),
                                    ));
                                }
                            },
                        );
                        let rect = row_ui.response.rect;
                        ui.painter().hline(
                            rect.x_range(),
                            rect.top(),
                            Stroke::new(1.0, p.border_subtle),
                        );
                    });
                }
                if !icon_ids.is_empty() {
                    actions.push(UiAction::LoadContentIcons(icon_ids));
                }
            });
    });
}

fn show_logs_tab(
    ui: &mut Ui,
    state: &mut InstanceDetailState,
    instance: &Instance,
    p: &Palette,
    has_icons: bool,
    actions: &mut Vec<UiAction>,
) {
    // Log filter toolbar
    components::card_frame(p, false)
        .inner_margin(Margin::symmetric(12, 9))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                let sw = (ui.available_width() * 0.34).clamp(150.0, 250.0);
                let prev_filter = state.log_filter.clone();
                components::search_bar(
                    ui,
                    &mut state.log_filter,
                    "Search logs...",
                    sw,
                    p,
                    has_icons,
                );
                if state.log_filter != prev_filter {
                    state.rebuild_filtered_logs();
                }

                for &lvl in LogLevelFilter::ALL {
                    let color = match lvl {
                        LogLevelFilter::All => p.accent,
                        LogLevelFilter::Info => p.blue,
                        LogLevelFilter::Warn => p.amber,
                        LogLevelFilter::Error => p.danger,
                    };
                    if components::filter_chip(
                        ui,
                        &lvl.to_string(),
                        state.log_level_filter == lvl,
                        color,
                        p,
                    )
                    .clicked()
                        && state.log_level_filter != lvl
                    {
                        state.log_level_filter = lvl;
                        state.rebuild_filtered_logs();
                    }
                }

                ui.horizontal_wrapped(|ui| {
                    if components::icon_btn(
                        ui,
                        IconKind::Trash,
                        28.0,
                        false,
                        !state.logs.is_empty(),
                        "Clear logs",
                        p,
                        has_icons,
                    )
                    .clicked()
                    {
                        state.clear_logs();
                    }
                    if components::icon_btn(
                        ui,
                        IconKind::Copy,
                        28.0,
                        false,
                        !state.logs.is_empty(),
                        "Copy logs to clipboard",
                        p,
                        has_icons,
                    )
                    .clicked()
                    {
                        let joined = state
                            .filtered_log_indices
                            .iter()
                            .filter_map(|&idx| state.logs.get(idx).map(String::as_str))
                            .collect::<Vec<_>>()
                            .join("\n");
                        ui.ctx().copy_text(joined);
                        actions.push(UiAction::Toast("Copied logs to clipboard.".to_string()));
                    }
                    if components::secondary_btn(
                        ui,
                        "Logs Folder",
                        Some(IconKind::Folder),
                        true,
                        p,
                        has_icons,
                    )
                    .clicked()
                    {
                        actions.push(UiAction::OpenPath(
                            PathBuf::from(&instance.path).join("logs"),
                        ));
                    }
                });
            });
        });

    if let Some(crash_path) = state.crash_report.clone() {
        components::accent_card_frame(p, p.danger)
            .inner_margin(Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("Crash report detected: {}", crash_path.display()))
                            .size(12.5)
                            .color(p.danger_hover),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if components::danger_btn(ui, "Open Report", None, true, p, has_icons)
                            .clicked()
                        {
                            actions.push(UiAction::OpenPath(crash_path));
                        }
                    });
                });
            });
    }

    // Virtualized monospace terminal view (O(visible_rows))
    Frame::new()
        .fill(p.bg_terminal)
        .stroke(Stroke::new(1.0, p.border_subtle))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(10))
        .show(ui, |ui| {
            let h = ui.available_height().max(120.0);
            ui.set_min_height(h);
            ui.set_width(ui.available_width());

            let total_rows = state.filtered_log_indices.len();
            if total_rows == 0 {
                ui.label(
                    RichText::new(if state.logs.is_empty() {
                        "No logs yet. Launch this instance to stream stdout/stderr here."
                    } else {
                        "No log lines match the active filter."
                    })
                    .font(FontId::new(11.5, FontFamily::Monospace))
                    .color(p.text_muted),
                );
                return;
            }

            let row_h = 16.0;
            let mono = FontId::new(11.5, FontFamily::Monospace);
            ScrollArea::vertical()
                .id_salt("instance_logs_scroll")
                .stick_to_bottom(true)
                .auto_shrink([false, false])
                .show_rows(ui, row_h, total_rows, |ui, row_range| {
                    for row in row_range {
                        if let Some(&idx) = state.filtered_log_indices.get(row)
                            && let Some(line) = state.logs.get(idx)
                        {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(line)
                                        .font(mono.clone())
                                        .color(log_line_color(line, p)),
                                )
                                .wrap_mode(egui::TextWrapMode::Extend),
                            );
                        }
                    }
                });
        });
}

#[allow(clippy::too_many_arguments)]
fn show_settings_tab(
    ui: &mut Ui,
    state: &mut InstanceDetailState,
    instance: &Instance,
    instance_icon: Option<&TextureHandle>,
    mc_versions: &[String],
    default_max_memory_mb: u32,
    p: &Palette,
    has_icons: bool,
    actions: &mut Vec<UiAction>,
) {
    ScrollArea::vertical()
        .id_salt("instance_settings_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if state.locks.reason(state.locks.detail_running).is_some() {
                ui.disable();
            }
            ui.spacing_mut().item_spacing.y = 14.0;

            // 1. Profile Identity card
            components::card_frame(p, false).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 10.0;
                ui.label(components::section_heading("General", p));

                ui.horizontal(|ui| {
                    components::instance_icon(ui, instance_icon, &instance.id, 56.0, 12);
                    ui.add_space(6.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 6.0;
                        ui.label(components::muted_text("Instance Name", 11.5, p));
                        ui.horizontal(|ui| {
                            ui.add_sized(
                                vec2(260.0, 32.0),
                                TextEdit::singleline(&mut state.edit_name)
                                    .margin(Margin::symmetric(10, 6)),
                            );
                            if components::primary_btn(
                                ui,
                                "Save Name",
                                None,
                                !state.edit_name.trim().is_empty(),
                                p,
                                has_icons,
                            )
                            .clicked()
                            {
                                actions.push(UiAction::SaveInstanceName);
                            }
                        });
                        ui.horizontal(|ui| {
                            if components::secondary_btn(
                                ui,
                                "Choose image",
                                Some(IconKind::Image),
                                true,
                                p,
                                has_icons,
                            )
                            .on_hover_text("Use a PNG, JPEG, WebP, or ICO image")
                            .clicked()
                            {
                                actions.push(UiAction::PickInstanceIcon);
                            }
                            if instance.icon_path.is_some()
                                && components::secondary_btn(
                                    ui,
                                    "Reset image",
                                    None,
                                    true,
                                    p,
                                    has_icons,
                                )
                                .clicked()
                            {
                                actions.push(UiAction::ClearInstanceIcon);
                            }
                            if components::secondary_btn(
                                ui,
                                "Repair Instance",
                                Some(IconKind::Wrench),
                                !state.locks.playing,
                                p,
                                has_icons,
                            )
                            .on_hover_text(
                                state
                                    .locks
                                    .reason(state.locks.playing)
                                    .unwrap_or("Re-check files on next launch"),
                            )
                            .clicked()
                            {
                                actions.push(UiAction::RepairInstance);
                            }
                        });
                    });
                });
            });

            // 2. Version & Loader card
            components::card_frame(p, false).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 10.0;
                ui.label(components::section_heading("Version & Loader", p));
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(components::muted_text("Minecraft Version", 11.5, p));
                        let sel = state.edit_mc_version.as_deref().unwrap_or("Select version");
                        egui::ComboBox::from_id_salt("edit_mc_ver")
                            .width(170.0)
                            .selected_text(sel)
                            .show_ui(ui, |ui| {
                                for ver in mc_versions {
                                    let is_sel =
                                        state.edit_mc_version.as_deref() == Some(ver.as_str());
                                    if ui.selectable_label(is_sel, ver).clicked() {
                                        state.edit_mc_version = Some(ver.clone());
                                        state.edit_loader_version = None;
                                        state.edit_loader_versions.clear();
                                        if state.edit_loader != LoaderChoice::Vanilla {
                                            actions.push(UiAction::FetchEditLoaderVersions);
                                        }
                                    }
                                }
                            });
                    });
                    ui.vertical(|ui| {
                        ui.label(components::muted_text("Loader", 11.5, p));
                        egui::ComboBox::from_id_salt("edit_loader")
                            .width(140.0)
                            .selected_text(state.edit_loader.to_string())
                            .show_ui(ui, |ui| {
                                for &lc in LoaderChoice::ALL {
                                    if ui
                                        .selectable_label(state.edit_loader == lc, lc.to_string())
                                        .clicked()
                                        && state.edit_loader != lc
                                    {
                                        state.edit_loader = lc;
                                        state.edit_loader_version = None;
                                        state.edit_loader_versions.clear();
                                        if lc != LoaderChoice::Vanilla {
                                            actions.push(UiAction::FetchEditLoaderVersions);
                                        }
                                    }
                                }
                            });
                    });
                    ui.vertical(|ui| {
                        ui.label(components::muted_text("Loader Version", 11.5, p));
                        if state.edit_loader == LoaderChoice::Vanilla {
                            ui.add_space(6.0);
                            ui.label(components::muted_text("Not needed", 12.0, p));
                        } else if state.loading_edit_loader_versions {
                            ui.add_space(6.0);
                            ui.label(components::muted_text("Loading...", 12.0, p));
                        } else {
                            let label = state
                                .edit_loader_version
                                .as_deref()
                                .unwrap_or("Select version");
                            egui::ComboBox::from_id_salt("edit_loader_ver")
                                .width(200.0)
                                .selected_text(label)
                                .show_ui(ui, |ui| {
                                    for ver in &state.edit_loader_versions {
                                        let is_sel = state.edit_loader_version.as_deref()
                                            == Some(ver.as_str());
                                        if ui.selectable_label(is_sel, ver).clicked() {
                                            state.edit_loader_version = Some(ver.clone());
                                        }
                                    }
                                });
                        }
                    });
                });
                let can_save = state.edit_mc_version.is_some()
                    && !state.loading_edit_loader_versions
                    && (state.edit_loader == LoaderChoice::Vanilla
                        || state.edit_loader_version.is_some());
                if components::primary_btn(
                    ui,
                    "Save Version & Loader",
                    None,
                    can_save,
                    p,
                    has_icons,
                )
                .clicked()
                {
                    actions.push(UiAction::SaveInstanceVersion);
                }
            });

            // 3. Java & Memory Overrides card with RAM Slider
            components::card_frame(p, false).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 10.0;
                ui.label(components::section_heading("Java, Memory & Hooks", p));

                ui.vertical(|ui| {
                    ui.label(components::muted_text(
                        "Java Executable Override (optional)",
                        11.5,
                        p,
                    ));
                    ui.horizontal(|ui| {
                        let w = (ui.available_width() - 108.0).max(160.0);
                        ui.add_sized(
                            vec2(w, 32.0),
                            TextEdit::singleline(&mut state.override_java_path)
                                .hint_text("Leave blank to auto-detect or use managed Java")
                                .margin(Margin::symmetric(10, 6)),
                        );
                        if components::secondary_btn(
                            ui,
                            "Browse...",
                            Some(IconKind::Folder),
                            true,
                            p,
                            has_icons,
                        )
                        .clicked()
                        {
                            actions.push(UiAction::PickOverrideJavaFile);
                        }
                    });
                });

                ui.vertical(|ui| {
                    let mut use_custom_ram = state.override_max_memory_mb.is_some();
                    ui.horizontal(|ui| {
                        if components::toggle_switch(ui, &mut use_custom_ram, p).changed() {
                            state.override_max_memory_mb = if use_custom_ram {
                                Some(default_max_memory_mb)
                            } else {
                                None
                            };
                        }
                        ui.label(components::semibold_text(
                            "Override Max Memory (RAM)",
                            13.0,
                            p.text_primary,
                        ));
                        if let Some(mb) = state.override_max_memory_mb {
                            components::badge(ui, format!("{mb} MB"), p.accent);
                        } else {
                            components::badge(
                                ui,
                                format!("Global ({default_max_memory_mb} MB)"),
                                p.text_muted,
                            );
                        }
                    });
                    if let Some(ref mut mb) = state.override_max_memory_mb {
                        ui.add(
                            egui::Slider::new(mb, 512..=32768)
                                .step_by(256.0)
                                .suffix(" MB"),
                        );
                    }
                });

                ui.vertical(|ui| {
                    ui.label(components::muted_text("Extra JVM Args (optional)", 11.5, p));
                    ui.add_sized(
                        vec2(ui.available_width(), 32.0),
                        TextEdit::singleline(&mut state.override_jvm_args)
                            .hint_text("e.g. -XX:+UseG1GC")
                            .margin(Margin::symmetric(10, 6)),
                    );
                });

                components::h_divider(ui, p);
                ui.label(components::semibold_text(
                    "Lifecycle Hooks",
                    13.5,
                    p.text_primary,
                ));

                for (label, hint, buf) in [
                    (
                        "Pre-launch command",
                        "Command run before Minecraft starts",
                        &mut state.hook_pre_launch,
                    ),
                    (
                        "Wrapper command",
                        "e.g. gamemoderun",
                        &mut state.hook_wrapper,
                    ),
                    (
                        "Post-exit command",
                        "Command run after Minecraft exits",
                        &mut state.hook_post_exit,
                    ),
                ] {
                    ui.vertical(|ui| {
                        ui.label(components::muted_text(label, 11.5, p));
                        ui.add_sized(
                            vec2(ui.available_width(), 32.0),
                            TextEdit::singleline(buf)
                                .hint_text(hint)
                                .margin(Margin::symmetric(10, 6)),
                        );
                    });
                }

                if components::primary_btn(ui, "Save Overrides", None, true, p, has_icons).clicked()
                {
                    actions.push(UiAction::SaveInstanceOverrides);
                }
            });
            ui.add_space(10.0);
        });
    let _ = icons::IconKind::Play;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installed_table_paints_project_and_creator_artwork() {
        use crate::api::models::{InstalledProject, ProjectCreator};

        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        let palette = Palette::for_theme(theme::AppTheme::default());
        let load = |name: &str| {
            ctx.load_texture(
                name,
                egui::ColorImage::filled([2, 2], Color32::WHITE),
                egui::TextureOptions::LINEAR,
            )
        };
        let textures = HashMap::from([
            ("project.png".to_owned(), load("project")),
            ("creator.png".to_owned(), load("creator")),
        ]);
        let metadata = InstalledMetadata {
            projects: HashMap::from([(
                "mod".into(),
                Some(InstalledProject {
                    title: "Example mod".into(),
                    icon_url: Some("project.png".into()),
                    creator: Some(ProjectCreator {
                        username: "Example creator".into(),
                        avatar_url: Some("creator.png".into()),
                    }),
                }),
            )]),
            versions: HashMap::from([("version".into(), Some("1.2.3".into()))]),
        };
        let mut state = InstanceDetailState {
            projects: vec![InstanceProject {
                id: 1,
                instance_id: "instance".into(),
                modrinth_project_id: "mod".into(),
                modrinth_version_id: "version".into(),
                project_type: "mod".into(),
                file_name: "example.jar".into(),
                enabled: true,
                rel_path: None,
                sha1: None,
                sha512: None,
                file_size: None,
                is_dependency: false,
                installed_at: None,
            }],
            ..Default::default()
        };
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(640.0, 420.0),
                )),
                ..Default::default()
            },
            |ui| {
                show_content_tab(
                    ui,
                    &mut state,
                    "instance",
                    &metadata,
                    &textures,
                    &palette,
                    false,
                    &mut Vec::new(),
                )
            },
        );
        let text: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some(text.galley.job.text.as_str()),
                _ => None,
            })
            .collect();
        assert!(text.contains(&"Example mod"));
        assert!(text.contains(&"Example creator"));
        assert!(text.contains(&"1.2.3"));
        let meshes = ctx.tessellate(output.shapes, output.pixels_per_point);
        for texture in textures.values() {
            assert!(meshes.iter().any(|shape| matches!(
                &shape.primitive, egui::epaint::Primitive::Mesh(mesh) if mesh.texture_id == texture.id()
            )));
        }
    }

    #[test]
    fn push_log_caps_at_max_and_filters_by_level_and_text() {
        let mut state = InstanceDetailState::default();
        for i in 0..(MAX_LOG_LINES + 15) {
            let level = if i % 3 == 0 {
                "INFO"
            } else if i % 3 == 1 {
                "WARN"
            } else {
                "ERROR"
            };
            state.push_log(format!("[12:00:00] [main/{level}]: msg {i}"));
        }
        assert_eq!(state.logs.len(), MAX_LOG_LINES);

        state.log_level_filter = LogLevelFilter::Error;
        state.rebuild_filtered_logs();
        assert!(state.filtered_log_len() > 0);
        for &idx in &state.filtered_log_indices {
            assert!(state.logs[idx].contains("/ERROR"));
        }

        state.log_filter = "msg 1005".to_string();
        state.log_level_filter = LogLevelFilter::All;
        state.rebuild_filtered_logs();
        assert_eq!(state.filtered_log_len(), 1);
    }

    #[test]
    fn clear_logs_releases_capacity() {
        let mut state = InstanceDetailState::default();
        for i in 0..200 {
            state.push_log(format!("line {i}"));
        }
        state.crash_report = Some(PathBuf::from("crash.txt"));
        state.clear_logs();
        assert!(state.logs.is_empty());
        assert_eq!(state.logs.capacity(), 0);
        assert!(state.filtered_log_indices.is_empty());
        assert!(state.crash_report.is_none());
    }
}
