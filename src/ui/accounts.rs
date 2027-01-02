//! Offline/local accounts and Java runtimes management view.

use std::path::PathBuf;

use egui::{
    Align, Color32, FontFamily, FontId, Frame, Label, Layout, Margin, RichText, ScrollArea, Stroke,
    TextEdit, Ui, vec2,
};

use crate::auth::is_offline_user;
use crate::db::{JavaVersionRecord, MinecraftUser};
use crate::ui::components;
use crate::ui::icons::IconKind;
use crate::ui::theme::Palette;
use crate::ui::types::{Removal, UiAction};

/// Java majors offered as managed Azul Zulu downloads, with their Minecraft coverage.
const ZULU_RUNTIMES: [(u32, &str); 3] =
    [(25, "MC 26.x+"), (21, "MC 1.20.5+"), (17, "MC 1.17–1.20.4")];

const ROW_ICON: f32 = 40.0;
const ROW_GAP: f32 = 10.0;
const RUNTIME_ACTIONS_W: f32 = 70.0;
const ACCOUNT_ACTIVE_ACTIONS_W: f32 = 32.0;
const ACCOUNT_INACTIVE_ACTIONS_W: f32 = 146.0;

/// UI state for the Accounts & Java tab.
#[derive(Debug, Default)]
pub struct AccountsState {
    pub users: Vec<MinecraftUser>,
    pub java_versions: Vec<JavaVersionRecord>,
    pub detecting_java: bool,
    pub installing_java_major: Option<u32>,
    pub offline_username_input: String,
    pub custom_java_path_input: String,
}

/// Returns `true` when the entered offline username matches the launcher rules.
fn valid_offline_username(input: &str) -> bool {
    let name = input.trim();
    (3..=16).contains(&name.chars().count())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Renders the local accounts and Java runtimes management tab.
pub fn show(
    ui: &mut Ui,
    state: &mut AccountsState,
    locks: super::locks::Locks,
    p: &Palette,
    has_icons: bool,
    actions: &mut Vec<UiAction>,
) {
    ScrollArea::vertical()
        .id_salt("accounts_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 15.0;

            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                ui.label(components::page_heading("Accounts & Java", p));
                ui.label(components::muted_text(
                    locks
                        .reason(locks.playing)
                        .unwrap_or("Manage local player profiles and Java runtimes for Minecraft."),
                    12.5,
                    p,
                ));
            });

            if locks.reason(locks.playing).is_some() {
                ui.disable();
            }
            show_accounts_section(ui, state, p, has_icons, actions);
            components::h_divider(ui, p);
            show_java_section(ui, state, p, has_icons, actions);
            ui.add_space(8.0);
        });
}

fn show_accounts_section(
    ui: &mut Ui,
    state: &mut AccountsState,
    p: &Palette,
    has_icons: bool,
    actions: &mut Vec<UiAction>,
) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 10.0;

        ui.horizontal(|ui| {
            ui.label(components::section_heading("Minecraft Accounts", p));
            ui.add_space(2.0);
            let label = match state.users.len() {
                0 => "No accounts".to_string(),
                1 => "1 account".to_string(),
                count => format!("{count} accounts"),
            };
            components::badge(ui, label, p.blue);
        });

        if !state.users.is_empty() {
            show_account_roster(ui, &state.users, p, has_icons, actions);
        }
        show_add_offline_account(ui, &mut state.offline_username_input, p, has_icons, actions);
    });
}

fn show_account_roster(
    ui: &mut Ui,
    users: &[MinecraftUser],
    p: &Palette,
    has_icons: bool,
    actions: &mut Vec<UiAction>,
) {
    components::card_frame(p, false)
        .inner_margin(Margin::same(6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());

            ui.spacing_mut().item_spacing.y = 2.0;
            for (index, user) in users.iter().enumerate() {
                show_account_row(ui, user, p, has_icons, actions);
                if index + 1 < users.len() {
                    inset_divider(ui, p);
                }
            }
        });
}

fn show_account_row(
    ui: &mut Ui,
    user: &MinecraftUser,
    p: &Palette,
    has_icons: bool,
    actions: &mut Vec<UiAction>,
) {
    let offline = is_offline_user(user);
    let (kind_label, kind_color) = if offline {
        ("OFFLINE", p.amber)
    } else {
        ("MICROSOFT", p.blue)
    };
    let (row_fill, row_stroke) = if user.active {
        (
            Palette::tint(p.accent, 20),
            Stroke::new(1.0, Palette::tint(p.accent, 78)),
        )
    } else {
        (Color32::TRANSPARENT, Stroke::NONE)
    };
    let icon_color = if user.active { p.accent } else { p.blue };
    let actions_w = if user.active {
        ACCOUNT_ACTIVE_ACTIONS_W
    } else {
        ACCOUNT_INACTIVE_ACTIONS_W
    };

    Frame::new()
        .fill(row_fill)
        .stroke(row_stroke)
        .corner_radius(egui::CornerRadius::same(9))
        .inner_margin(Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let row_w = ui.available_width();
            let mid_w = (row_w - ROW_ICON - actions_w - ROW_GAP * 2.0).max(120.0);

            ui.allocate_ui_with_layout(
                vec2(row_w, 44.0),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.spacing_mut().item_spacing.x = ROW_GAP;
                    components::rounded_icon(ui, None, IconKind::User, icon_color, ROW_ICON, 10);

                    ui.allocate_ui_with_layout(
                        vec2(mid_w, 40.0),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_width(mid_w);
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                ui.add(
                                    Label::new(components::semibold_text(
                                        &user.username,
                                        15.0,
                                        p.text_primary,
                                    ))
                                    .truncate(),
                                );
                                components::badge(ui, kind_label, kind_color);
                                if user.active {
                                    components::status_pill(ui, "Active", p.accent);
                                }
                            });
                            ui.add(
                                Label::new(
                                    RichText::new(&user.uuid)
                                        .font(FontId::new(10.5, FontFamily::Monospace))
                                        .color(p.text_muted),
                                )
                                .truncate(),
                            )
                            .on_hover_text(&user.uuid);
                        },
                    );

                    ui.allocate_ui_with_layout(
                        vec2(actions_w, 38.0),
                        Layout::right_to_left(Align::Center),
                        |ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            if components::icon_btn(
                                ui,
                                IconKind::Trash,
                                32.0,
                                true,
                                true,
                                "Remove account",
                                p,
                                has_icons,
                            )
                            .clicked()
                            {
                                actions.push(UiAction::ConfirmRemoval(Removal::Account(
                                    user.uuid.clone(),
                                )));
                            }
                            if !user.active
                                && components::secondary_btn(
                                    ui,
                                    "Set active",
                                    None,
                                    true,
                                    p,
                                    has_icons,
                                )
                                .clicked()
                            {
                                actions.push(UiAction::SetActiveAccount(user.uuid.clone()));
                            }
                        },
                    );
                },
            );
        });
}

fn show_add_offline_account(
    ui: &mut Ui,
    username_input: &mut String,
    p: &Palette,
    has_icons: bool,
    actions: &mut Vec<UiAction>,
) {
    components::card_frame(p, true).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 7.0;

        ui.label(components::semibold_text(
            "Add offline account",
            14.5,
            p.text_primary,
        ));

        let valid = valid_offline_username(username_input);
        let mut submit = false;
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if components::primary_btn(
                    ui,
                    "Add account",
                    Some(IconKind::Plus),
                    valid,
                    p,
                    has_icons,
                )
                .clicked()
                    && valid
                {
                    submit = true;
                }
                let resp = ui.add_sized(
                    vec2(ui.available_width(), components::ACTION_HEIGHT),
                    TextEdit::singleline(username_input)
                        .hint_text("Username (e.g. Steve)")
                        .margin(Margin::symmetric(10, 8)),
                );
                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && valid {
                    submit = true;
                }
            });
        });

        let trimmed = username_input.trim();
        let (hint, hint_color) = if !trimmed.is_empty() && !valid {
            (
                "Use 3–16 letters, numbers, or underscores only.",
                p.amber,
            )
        } else {
            (
                "3–16 characters: letters, numbers, or underscores. Offline accounts are stored on this PC.",
                p.text_muted,
            )
        };
        ui.add(Label::new(RichText::new(hint).size(11.5).color(hint_color)).wrap());

        if submit {
            actions.push(UiAction::CreateOfflineAccount);
        }
    });
}

fn show_java_section(
    ui: &mut Ui,
    state: &mut AccountsState,
    p: &Palette,
    has_icons: bool,
    actions: &mut Vec<UiAction>,
) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 10.0;

        ui.horizontal(|ui| {
            ui.label(components::section_heading("Java Runtimes", p));
            ui.add_space(2.0);
            let label = match state.java_versions.len() {
                0 => "None found".to_string(),
                1 => "1 runtime".to_string(),
                count => format!("{count} runtimes"),
            };
            components::badge(ui, label, p.blue);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if components::secondary_btn(
                    ui,
                    if state.detecting_java {
                        "Scanning..."
                    } else {
                        "Auto-Detect Java"
                    },
                    Some(IconKind::Refresh),
                    !state.detecting_java,
                    p,
                    has_icons,
                )
                .clicked()
                {
                    actions.push(UiAction::DetectJava);
                }
            });
        });

        show_installed_java_list(ui, &state.java_versions, p, has_icons, actions);

        ui.add_space(2.0);
        ui.horizontal(|ui| {
            ui.label(components::semibold_text(
                "Azul Zulu downloads",
                13.0,
                p.text_secondary,
            ));
            ui.label(components::muted_text(
                "Managed automatically by RustRinth",
                11.5,
                p,
            ));
        });
        show_zulu_grid(
            ui,
            &state.java_versions,
            state.installing_java_major,
            p,
            has_icons,
            actions,
        );

        show_custom_java_import(ui, &mut state.custom_java_path_input, p, has_icons, actions);
    });
}

fn show_installed_java_list(
    ui: &mut Ui,
    java_versions: &[JavaVersionRecord],
    p: &Palette,
    has_icons: bool,
    actions: &mut Vec<UiAction>,
) {
    components::card_frame(p, false)
        .inner_margin(Margin::same(6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());

            if java_versions.is_empty() {
                Frame::new()
                    .inner_margin(Margin::symmetric(10, 10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 12.0;
                            components::rounded_icon(
                                ui,
                                None,
                                IconKind::Wrench,
                                p.text_muted,
                                40.0,
                                10,
                            );
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 3.0;
                                ui.label(components::semibold_text(
                                    "No Java runtimes found",
                                    14.5,
                                    p.text_primary,
                                ));
                                ui.add(
                                    Label::new(components::muted_text(
                                        "Use Auto-Detect above, download a recommended runtime below, or add a custom path.",
                                        12.0,
                                        p,
                                    ))
                                    .wrap(),
                                );
                            });
                        });
                    });
                return;
            }

            ui.spacing_mut().item_spacing.y = 2.0;
            for (index, jv) in java_versions.iter().enumerate() {
                show_java_row(ui, jv, p, has_icons, actions);
                if index + 1 < java_versions.len() {
                    inset_divider(ui, p);
                }
            }
        });
}

fn show_java_row(
    ui: &mut Ui,
    jv: &JavaVersionRecord,
    p: &Palette,
    has_icons: bool,
    actions: &mut Vec<UiAction>,
) {
    Frame::new()
        .inner_margin(Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let row_w = ui.available_width();
            let mid_w = (row_w - ROW_ICON - RUNTIME_ACTIONS_W - ROW_GAP * 2.0).max(120.0);

            ui.allocate_ui_with_layout(
                vec2(row_w, 42.0),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.spacing_mut().item_spacing.x = ROW_GAP;
                    components::rounded_icon(ui, None, IconKind::Wrench, p.blue, ROW_ICON, 10);

                    ui.allocate_ui_with_layout(
                        vec2(mid_w, 40.0),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_width(mid_w);
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                ui.label(components::semibold_text(
                                    &jv.full_version,
                                    14.0,
                                    p.text_primary,
                                ));
                                components::badge(ui, &jv.architecture, p.text_secondary);
                                components::badge(ui, &jv.source, p.purple);
                            });
                            ui.add(
                                Label::new(
                                    RichText::new(&jv.path)
                                        .font(FontId::new(10.5, FontFamily::Monospace))
                                        .color(p.text_muted),
                                )
                                .truncate(),
                            );
                        },
                    );

                    ui.allocate_ui_with_layout(
                        vec2(RUNTIME_ACTIONS_W, 32.0),
                        Layout::right_to_left(Align::Center),
                        |ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            if components::icon_btn(
                                ui,
                                IconKind::Trash,
                                32.0,
                                true,
                                true,
                                "Remove runtime",
                                p,
                                has_icons,
                            )
                            .clicked()
                            {
                                actions.push(UiAction::ConfirmRemoval(Removal::Runtime(
                                    jv.major_version,
                                )));
                            }
                            if components::icon_btn(
                                ui,
                                IconKind::Folder,
                                32.0,
                                false,
                                true,
                                "Open folder",
                                p,
                                has_icons,
                            )
                            .clicked()
                                && let Some(parent) = PathBuf::from(&jv.path).parent()
                            {
                                actions.push(UiAction::OpenPath(parent.to_path_buf()));
                            }
                        },
                    );
                },
            );
        });
}

fn show_zulu_grid(
    ui: &mut Ui,
    java_versions: &[JavaVersionRecord],
    installing_major: Option<u32>,
    p: &Palette,
    has_icons: bool,
    actions: &mut Vec<UiAction>,
) {
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        ui.columns_const(|columns: &mut [Ui; 3]| {
            for (column, (major, mc_range)) in columns.iter_mut().zip(ZULU_RUNTIMES) {
                let card_w = column.available_width();
                let installed = java_versions
                    .iter()
                    .any(|jv| jv.major_version == i64::from(major));
                let is_installing = installing_major == Some(major);
                let any_installing = installing_major.is_some();

                column.scope(|ui| {
                    ui.set_width(card_w);
                    components::card_frame(p, false)
                        .inner_margin(Margin::same(14))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.spacing_mut().item_spacing.y = 8.0;

                            ui.horizontal(|ui| {
                                ui.label(components::semibold_text(
                                    format!("Java {major}"),
                                    15.0,
                                    p.text_primary,
                                ));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if installed {
                                        components::status_pill(ui, "Installed", p.accent);
                                    } else {
                                        components::badge(ui, "Missing", p.text_muted);
                                    }
                                });
                            });
                            ui.label(components::muted_text(
                                format!("Azul Zulu · {mc_range}"),
                                11.5,
                                p,
                            ));

                            let (label, variant, icon) = if is_installing {
                                (
                                    "Installing...",
                                    components::BtnVariant::Secondary,
                                    IconKind::Download,
                                )
                            } else if installed {
                                (
                                    "Reinstall",
                                    components::BtnVariant::Secondary,
                                    IconKind::Refresh,
                                )
                            } else {
                                (
                                    "Download",
                                    components::BtnVariant::Primary,
                                    IconKind::Download,
                                )
                            };
                            if components::styled_btn(
                                ui,
                                label,
                                Some(icon),
                                variant,
                                !any_installing,
                                ui.available_width(),
                                32.0,
                                p,
                                has_icons,
                            )
                            .clicked()
                            {
                                actions.push(UiAction::InstallZuluJava(major));
                            }
                        });
                });
            }
        });
    });
}

fn show_custom_java_import(
    ui: &mut Ui,
    path_input: &mut String,
    p: &Palette,
    has_icons: bool,
    actions: &mut Vec<UiAction>,
) {
    components::card_frame(p, true).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 7.0;

        ui.label(components::semibold_text(
            "Add a custom runtime",
            14.5,
            p.text_primary,
        ));
        ui.add(
            Label::new(components::muted_text(
                "Select java.exe or javaw.exe, or scan a folder for runtimes.",
                11.5,
                p,
            ))
            .wrap(),
        );

        let can_add = !path_input.trim().is_empty();
        let mut submit = false;
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if components::primary_btn(ui, "Add", Some(IconKind::Plus), can_add, p, has_icons)
                    .clicked()
                    && can_add
                {
                    submit = true;
                }
                if components::secondary_btn(
                    ui,
                    "Folder",
                    Some(IconKind::Folder),
                    true,
                    p,
                    has_icons,
                )
                .clicked()
                {
                    actions.push(UiAction::PickCustomJavaFolder);
                }
                if components::secondary_btn(ui, "File", Some(IconKind::Folder), true, p, has_icons)
                    .clicked()
                {
                    actions.push(UiAction::PickCustomJavaFile);
                }

                let resp = ui.add_sized(
                    vec2(ui.available_width(), components::ACTION_HEIGHT),
                    TextEdit::singleline(path_input)
                        .hint_text("Path to java.exe, javaw.exe, or folder...")
                        .margin(Margin::symmetric(10, 8)),
                );
                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && can_add {
                    submit = true;
                }
            });
        });

        if submit {
            actions.push(UiAction::AddCustomJavaPath);
        }
    });
}

fn inset_divider(ui: &mut Ui, p: &Palette) {
    Frame::new()
        .inner_margin(Margin::symmetric(10, 0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::h_divider(ui, p);
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::theme::{self, AppTheme};

    fn sample_user(uuid: &str, username: &str, active: bool) -> MinecraftUser {
        MinecraftUser {
            uuid: uuid.to_string(),
            active,
            username: username.to_string(),
            access_token: "0".to_string(),
            refresh_token: crate::auth::OFFLINE_REFRESH_MARKER.to_string(),
            expires: i64::MAX,
        }
    }

    #[test]
    fn offline_username_validation_matches_launcher_rules() {
        assert!(!valid_offline_username(""));
        assert!(!valid_offline_username("ab"));
        assert!(!valid_offline_username("two words"));
        assert!(!valid_offline_username("bad-name"));
        assert!(!valid_offline_username("name_that_is_too_long"));
        assert!(valid_offline_username("Steve"));
        assert!(valid_offline_username("  Alex_123  "));
        assert!(valid_offline_username("abcdefghijklmnop"));
    }

    #[test]
    fn accounts_page_stays_inside_a_compact_viewport() {
        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        let palette = Palette::for_theme(AppTheme::default());
        let mut state = AccountsState {
            users: vec![
                sample_user("00000000-0000-3000-8000-000000000001", "Steve", true),
                sample_user("00000000-0000-3000-8000-000000000002", "Alex", false),
            ],
            java_versions: vec![
                JavaVersionRecord {
                    major_version: 25,
                    full_version: "25.0.5.1".into(),
                    architecture: "amd64".into(),
                    path: r"C:\Users\player\AppData\Roaming\ModrinthApp\meta\java_versions\zulu25.38.201-ca-jre25.0.5.1-win_x64\bin\java.exe".into(),
                    source: "modrinth-app".into(),
                },
                JavaVersionRecord {
                    major_version: 21,
                    full_version: "21.0.9".into(),
                    architecture: "aarch64".into(),
                    path: r"C:\Program Files\Eclipse Adoptium\jdk-21.0.9\bin\javaw.exe".into(),
                    source: "custom".into(),
                },
            ],
            detecting_java: false,
            installing_java_major: None,
            offline_username_input: "NewPlayer".into(),
            custom_java_path_input: r"C:\Program Files\Java\jdk-21\bin\java.exe".into(),
        };
        let width = 640.0;
        let mut actions = Vec::new();
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(width, 900.0),
                )),
                ..Default::default()
            },
            |ui| {
                show(
                    ui,
                    &mut state,
                    Default::default(),
                    &palette,
                    false,
                    &mut actions,
                )
            },
        );

        let overflow: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|clipped| {
                let rect = clipped.shape.visual_bounding_rect();
                (rect.left() < -1.0 || rect.right() > width + 1.0).then(|| format!("{:?}", rect))
            })
            .collect();
        assert!(
            overflow.is_empty(),
            "Accounts & Java content escaped the viewport: {overflow:?}"
        );

        let text: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) => Some(text.galley.job.text.as_str()),
                _ => None,
            })
            .collect();
        assert!(text.contains(&"Steve"));
        assert!(text.contains(&"Alex"));
        assert!(text.contains(&"25.0.5.1"));
        assert!(text.contains(&"2 runtimes"));
    }
}
