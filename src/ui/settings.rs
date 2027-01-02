//! Global application settings: live visual theme cards, launch behavior toggle,
//! smooth RAM allocation slider, resolution/JVM defaults, data folder, and cache reset.

use std::path::PathBuf;

use egui::{
    Align, CornerRadius, CursorIcon, FontFamily, FontId, Frame, Layout, Margin, Rect, RichText,
    ScrollArea, Sense, Stroke, StrokeKind, TextEdit, Ui, pos2, vec2,
};

use crate::db::AppSettings;
use crate::ui::components;
use crate::ui::icons::{self, IconKind};
use crate::ui::theme::{AppTheme, Palette};
use crate::ui::types::UiAction;

/// UI state for the Settings tab.
#[derive(Debug, Clone)]
pub struct SettingsState {
    pub theme: AppTheme,
    pub close_on_launch: bool,
    pub saved: LaunchDefaults,
    pub draft: LaunchDefaults,
    pub saving: Option<LaunchDefaults>,
    pub data_dir: String,
    pub clearing_cache: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LaunchDefaults {
    pub memory: u32,
    pub width: String,
    pub height: String,
    pub args: String,
}

impl LaunchDefaults {
    pub fn resolution(&self) -> Option<(u32, u32)> {
        let width = self.width.trim().parse::<u32>().ok()?;
        let height = self.height.trim().parse::<u32>().ok()?;
        (width > 0 && height > 0).then_some((width, height))
    }
}

impl SettingsState {
    pub fn new(settings: AppSettings, data_dir: String) -> Self {
        let saved = LaunchDefaults {
            memory: settings.default_max_memory_mb.clamp(512, 32768),
            width: settings.default_resolution_w.to_string(),
            height: settings.default_resolution_h.to_string(),
            args: settings.custom_java_args,
        };
        Self {
            theme: AppTheme::from_str_lossy(&settings.theme),
            close_on_launch: settings.close_on_launch,
            draft: saved.clone(),
            saved,
            saving: None,
            data_dir,
            clearing_cache: false,
        }
    }
}

/// Renders global launcher settings.
pub fn show(
    ui: &mut Ui,
    state: &mut SettingsState,
    locks: super::locks::Locks,
    p: &Palette,
    has_icons: bool,
    actions: &mut Vec<UiAction>,
) {
    ScrollArea::vertical()
        .id_salt("settings_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 14.0;

            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.horizontal(|ui| {
                    ui.label(components::page_heading("Settings", p));
                    components::badge(ui, format!("v{}", env!("CARGO_PKG_VERSION")), p.accent);
                });
                ui.label(components::muted_text(
                    "Theme and launcher behavior save automatically.",
                    12.5,
                    p,
                ));
            });

            // Appearance card with visual theme preview cards
            components::card_frame(p, false).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 10.0;
                ui.horizontal(|ui| {
                    icons::icon_widget(ui, IconKind::Palette, 16.0, p.accent, has_icons);
                    ui.label(components::section_heading("Appearance", p));
                });

                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    for &theme_opt in AppTheme::ALL {
                        let preview = Palette::for_theme(theme_opt);
                        let active = state.theme == theme_opt;
                        let (rect, resp) = ui.allocate_exact_size(vec2(190.0, 64.0), Sense::click());
                        if resp.hovered() {
                            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                        }
                        let ht = ui.ctx().animate_bool_responsive(resp.id, resp.hovered());
                        ui.painter().rect_filled(
                            rect,
                            CornerRadius::same(12),
                            preview.bg_canvas,
                        );
                        ui.painter().rect_stroke(
                            rect,
                            CornerRadius::same(12),
                            Stroke::new(
                                if active { 2.0 } else { 1.0 },
                                if active {
                                    p.accent
                                } else {
                                    Palette::blend(p.border_subtle, p.border_strong, ht)
                                },
                            ),
                            StrokeKind::Inside,
                        );
                        // Swatch dots
                        let y = rect.top() + 24.0;
                        ui.painter().circle_filled(pos2(rect.left() + 22.0, y), 8.0, preview.bg_chrome);
                        ui.painter().circle_filled(pos2(rect.left() + 42.0, y), 8.0, preview.bg_card);
                        ui.painter().circle_filled(pos2(rect.left() + 62.0, y), 8.0, preview.accent);
                        if active {
                            icons::paint_icon(
                                ui.painter(),
                                Rect::from_center_size(pos2(rect.right() - 20.0, y), vec2(14.0, 14.0)),
                                IconKind::Check,
                                p.accent,
                                has_icons,
                            );
                        }
                        ui.painter().text(
                            pos2(rect.left() + 14.0, rect.bottom() - 20.0),
                            egui::Align2::LEFT_CENTER,
                            theme_opt.display_name(),
                            FontId::new(13.0, crate::ui::theme::semibold_family()),
                            preview.text_primary,
                        );
                        if resp.clicked() && !active {
                            state.theme = theme_opt;
                            actions.push(UiAction::ThemeSelected(theme_opt));
                        }
                    }
                });
            });

            // Launch & Memory Defaults card
            components::card_frame(p, false).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 12.0;
                ui.horizontal(|ui| {
                    if ui.add_enabled_ui(!locks.busy, |ui| components::toggle_switch(ui, &mut state.close_on_launch, p)).inner.changed() {
                        actions.push(UiAction::CloseOnLaunchToggled(state.close_on_launch));
                    }
                    ui.label(RichText::new(
                        "Close RustRinth when Minecraft starts",
                    )
                    .size(13.0)
                    .color(p.text_primary));
                });

                components::h_divider(ui, p);
                ui.label(components::section_heading("Launch defaults", p));

                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    ui.label(components::semibold_text("Maximum memory", 13.0, p.text_primary));
                    ui.spacing_mut().slider_width = (ui.available_width() - 110.0).min(380.0);
                    ui.add(
                        egui::Slider::new(&mut state.draft.memory, 512..=32768)
                            .step_by(256.0)
                            .suffix(" MB"),
                    );
                });

                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(components::muted_text("Window width (px)", 12.0, p));
                        ui.add_sized(
                            vec2(130.0, 32.0),
                            TextEdit::singleline(&mut state.draft.width)
                                .margin(Margin::symmetric(10, 6)),
                        );
                    });
                    ui.vertical(|ui| {
                        ui.label(components::muted_text("Window height (px)", 12.0, p));
                        ui.add_sized(
                            vec2(130.0, 32.0),
                            TextEdit::singleline(&mut state.draft.height)
                                .margin(Margin::symmetric(10, 6)),
                        );
                    });
                });

                let valid = state.draft.resolution().is_some();
                if !valid {
                    ui.label(RichText::new("Enter a positive whole number for each dimension.").size(13.0).color(p.danger));
                }
                ui.vertical(|ui| {
                    ui.label(components::muted_text("JVM arguments (optional)", 12.0, p));
                    ui.add_sized(
                        vec2(ui.available_width(), 32.0),
                        TextEdit::singleline(&mut state.draft.args)
                            .hint_text("e.g. -XX:+UseG1GC -Dsome.flag=true")
                            .margin(Margin::symmetric(10, 6)),
                    );
                });

                let dirty = state.draft != state.saved;
                let saving = state.saving.is_some();
                ui.horizontal(|ui| {
                    if components::primary_btn(ui, if saving { "Saving…" } else { "Save changes" }, None, dirty && valid && !locks.busy, p, has_icons).clicked() {
                        actions.push(UiAction::SaveLaunchDefaults);
                    }
                    if dirty && !saving {
                        if components::secondary_btn(ui, "Discard", None, true, p, has_icons).clicked() {
                            state.draft = state.saved.clone();
                        }
                        components::badge(ui, "Unsaved changes", p.amber);
                    }
                });
            });

            // Data Storage & Cache card
            components::card_frame(p, false).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 10.0;
                ui.label(components::section_heading("Storage", p));
                Frame::new()
                    .fill(p.bg_terminal)
                    .stroke(Stroke::new(1.0, p.border_subtle))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::symmetric(12, 9))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(egui::Label::new(
                            RichText::new(&state.data_dir)
                                .font(FontId::new(12.0, FontFamily::Monospace))
                                .color(p.text_primary),
                        ).truncate());
                    });

                ui.horizontal(|ui| {
                    if components::secondary_btn(
                        ui,
                        "Open data folder",
                        Some(IconKind::Folder),
                        true,
                        p,
                        has_icons,
                    )
                    .clicked()
                    {
                        actions.push(UiAction::OpenPath(PathBuf::from(&state.data_dir)));
                    }
                    if components::icon_btn(ui, IconKind::Copy, 34.0, false, true, "Copy folder path", p, has_icons).clicked() {
                        ui.ctx().copy_text(state.data_dir.clone());
                        actions.push(UiAction::Toast("Folder path copied.".into()));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if components::danger_btn(
                            ui,
                            if state.clearing_cache {
                                "Clearing..."
                            } else {
                                "Clear cache"
                            },
                            Some(IconKind::Trash),
                            locks.reason(locks.playing).is_none(),
                            p,
                            has_icons,
                        )
                        .on_hover_text(locks.reason(locks.playing).unwrap_or("Clear cached project details and icons. Installed files stay in place."))
                        .clicked()
                        {
                            actions.push(UiAction::ClearAppCache);
                        }
                    });
                });
            });

            ui.add_space(10.0);
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dimensions_must_be_positive_integers() {
        let mut state = SettingsState::new(AppSettings::default(), String::new());
        for value in ["0", "-1", "", "1.5", "4294967296"] {
            state.draft.width = value.into();
            assert_eq!(state.draft.resolution(), None);
        }
        state.draft.width = " 1280 ".into();
        state.draft.height = "720".into();
        assert_eq!(state.draft.resolution(), Some((1280, 720)));
    }
}
