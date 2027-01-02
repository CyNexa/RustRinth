//! Session notifications, quick navigation, and removal confirmations.
use std::collections::VecDeque;
use std::time::Instant;

use egui::{
    Align, Context, Frame, Key, Label, Layout, Margin, RichText, ScrollArea, Sense, Ui, vec2,
};

use super::{
    Tab, UiAction, components,
    icons::{self, IconKind},
    theme::Palette,
    types::Removal,
};
use crate::db::Instance;

#[derive(Default)]
pub struct Notifications {
    messages: VecDeque<(String, Instant)>,
    pub unread: bool,
}

impl Notifications {
    pub fn record(&mut self, message: &str, now: Instant) {
        self.messages.push_front((message.to_owned(), now));
        self.messages.truncate(40);
        self.unread = true;
    }

    fn show(&mut self, ui: &mut Ui, p: &Palette) {
        self.unread = false;
        ui.horizontal(|ui| {
            ui.label(components::muted_text("This session", 13.0, p));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if components::secondary_btn(
                    ui,
                    "Clear all",
                    None,
                    !self.messages.is_empty(),
                    p,
                    true,
                )
                .clicked()
                {
                    self.messages.clear();
                }
            });
        });
        components::h_divider(ui, p);
        if self.messages.is_empty() {
            ui.add_space(22.0);
            ui.vertical_centered(|ui| {
                icons::icon_widget(ui, IconKind::Bell, 30.0, p.text_muted, true);
                ui.label(components::semibold_text(
                    "No notifications yet",
                    15.0,
                    p.text_primary,
                ));
                ui.label(components::muted_text(
                    "Launcher messages will appear here.",
                    13.0,
                    p,
                ));
            });
            ui.add_space(22.0);
            return;
        }
        ScrollArea::vertical()
            .max_height(310.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for (index, (message, time)) in self.messages.iter().enumerate() {
                    if index > 0 {
                        components::h_divider(ui, p);
                    }
                    let mins = time.elapsed().as_secs() / 60;
                    let age = match mins {
                        0 => "Just now".to_string(),
                        1..=59 => format!("{mins} min ago"),
                        _ => format!("{} h ago", mins / 60),
                    };
                    ui.horizontal(|ui| {
                        ui.label(components::muted_text(age, 12.0, p));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if components::icon_btn(
                                ui,
                                IconKind::Copy,
                                26.0,
                                false,
                                true,
                                "Copy message",
                                p,
                                true,
                            )
                            .clicked()
                            {
                                ui.ctx().copy_text(message.clone());
                            }
                        });
                    });
                    ui.add(
                        Label::new(RichText::new(message).size(14.0).color(p.text_primary)).wrap(),
                    );
                }
            });
    }
}

#[derive(Default)]
pub struct QuickOpen {
    query: String,
    selected: usize,
    focused: bool,
}

fn matches_query(label: &str, query: &str) -> bool {
    let label = label.to_lowercase();
    query
        .split_whitespace()
        .all(|word| label.contains(&word.to_lowercase()))
}

impl QuickOpen {
    fn show(&mut self, ui: &mut Ui, instances: &[Instance], p: &Palette) -> Option<UiAction> {
        let (up, down, enter) = ui.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::NONE, Key::ArrowUp),
                i.consume_key(egui::Modifiers::NONE, Key::ArrowDown),
                i.consume_key(egui::Modifiers::NONE, Key::Enter),
            )
        });
        let width = ui.available_width();
        let (field, cleared) = components::search_bar(
            ui,
            &mut self.query,
            "Search instances and actions",
            width,
            p,
            true,
        );
        let reset = !self.focused || field.changed() || cleared;
        if reset || up || down {
            field.request_focus();
            self.focused = true;
        }
        let mut rows = vec![
            (
                IconKind::Play,
                "Library".to_owned(),
                "Ctrl+1",
                UiAction::Navigate(Tab::Instances),
            ),
            (
                IconKind::Compass,
                "Discover".into(),
                "Ctrl+F",
                UiAction::Navigate(Tab::Search),
            ),
            (
                IconKind::Plus,
                "New instance".into(),
                "Ctrl+N",
                UiAction::OpenCreateModal,
            ),
            (
                IconKind::User,
                "Accounts & Java".into(),
                "",
                UiAction::Navigate(Tab::Accounts),
            ),
            (
                IconKind::Settings,
                "Settings".into(),
                "Ctrl+,",
                UiAction::Navigate(Tab::Settings),
            ),
            (
                IconKind::Bell,
                "Notifications".into(),
                "Ctrl+J",
                UiAction::Notifications,
            ),
        ];
        rows.extend(instances.iter().map(|item| {
            (
                IconKind::Cube,
                format!("{} · {} {}", item.name, item.loader, item.mc_version),
                "Instance",
                UiAction::OpenInstanceDetail(item.id.clone()),
            )
        }));
        rows.retain(|(_, label, _, _)| matches_query(label, &self.query));
        if reset || self.selected >= rows.len() {
            self.selected = 0;
        }
        if up {
            self.selected = self
                .selected
                .checked_sub(1)
                .unwrap_or(rows.len().saturating_sub(1));
        }
        if down {
            self.selected = (self.selected + 1) % rows.len().max(1);
        }
        let mut chosen = None;
        ScrollArea::vertical()
            .max_height(298.0)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                if rows.is_empty() {
                    ui.add_space(16.0);
                    ui.vertical_centered(|ui| {
                        ui.label("No matches. Try a name, loader or version.");
                    });
                }
                for (index, (icon, label, hint, action)) in rows.into_iter().enumerate() {
                    let selected = index == self.selected;
                    let (rect, response) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 39.0), Sense::click());
                    if selected && (reset || up || down) {
                        response.scroll_to_me(None);
                    }
                    if selected || response.hovered() {
                        ui.painter().rect_filled(
                            rect,
                            8,
                            if selected {
                                Palette::tint(p.accent, 26)
                            } else {
                                p.bg_card_hover
                            },
                        );
                    }
                    let color = if selected { p.accent } else { p.text_secondary };
                    ui.scope_builder(
                        egui::UiBuilder::new()
                            .max_rect(rect.shrink2(vec2(11.0, 0.0)))
                            .layout(Layout::left_to_right(Align::Center)),
                        |ui| {
                            icons::icon_widget(ui, icon, 18.0, color, true);
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(components::muted_text(hint, 12.0, p));
                                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                    ui.add(
                                        Label::new(components::semibold_text(
                                            label,
                                            14.0,
                                            p.text_primary,
                                        ))
                                        .truncate()
                                        .selectable(false),
                                    );
                                });
                            });
                        },
                    );
                    if response
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                        || (selected && enter)
                    {
                        chosen = Some(action);
                    }
                }
            });
        components::h_divider(ui, p);
        ui.label(components::muted_text(
            "Up / Down to select     Enter to open     Esc to close",
            12.0,
            p,
        ));
        chosen
    }
}

#[derive(Default)]
pub enum Overlay {
    #[default]
    Closed,
    Quick(QuickOpen),
    History,
    Confirm(Removal, String),
}

impl Overlay {
    pub fn show(
        &mut self,
        ctx: &Context,
        instances: &[Instance],
        history: &mut Notifications,
        p: &Palette,
    ) -> Option<UiAction> {
        let mut open = true;
        let mut result = None;
        match self {
            Self::Closed => return None,
            Self::Quick(search) => {
                components::modal_dialog(
                    ctx,
                    "quick_open",
                    "Quick open",
                    480.0,
                    p,
                    true,
                    &mut open,
                    |ui| {
                        result = search.show(ui, instances, p);
                    },
                );
            }
            Self::History => {
                components::modal_dialog(
                    ctx,
                    "notifications",
                    "Notifications",
                    460.0,
                    p,
                    true,
                    &mut open,
                    |ui| history.show(ui, p),
                );
            }
            Self::Confirm(target, description) => {
                let title = match target {
                    Removal::Account(_) => "Remove account?",
                    Removal::Runtime(_) => "Remove Java runtime?",
                    Removal::Project(_) => "Remove installed file?",
                };
                let mut cancel = false;
                components::modal_dialog(
                    ctx,
                    "remove_item",
                    title,
                    410.0,
                    p,
                    true,
                    &mut open,
                    |ui| {
                        Frame::new()
                            .inner_margin(Margin::symmetric(0, 6))
                            .show(ui, |ui| {
                                ui.add(
                                    Label::new(
                                        RichText::new(description.as_str())
                                            .size(14.0)
                                            .color(p.text_secondary),
                                    )
                                    .wrap(),
                                );
                            });
                        components::h_divider(ui, p);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if components::danger_btn(
                                ui,
                                "Remove",
                                Some(IconKind::Trash),
                                true,
                                p,
                                true,
                            )
                            .clicked()
                            {
                                result = Some(match target {
                                    Removal::Account(id) => UiAction::RemoveAccount(id.clone()),
                                    Removal::Runtime(major) => UiAction::RemoveJavaVersion(*major),
                                    Removal::Project(id) => UiAction::RemoveInstalledProject(*id),
                                });
                            }
                            cancel = components::secondary_btn(ui, "Cancel", None, true, p, true)
                                .clicked();
                        });
                    },
                );
                open &= !cancel;
            }
        }
        if !open || result.is_some() {
            *self = Self::Closed;
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_accepts_multiple_terms_in_any_order() {
        assert!(matches_query("Adventure · Fabric 1.21", "1.21   ADV fab"));
        assert!(!matches_query("Adventure · Fabric 1.21", "adv forge"));
    }

    #[test]
    fn history_keeps_latest_forty() {
        let mut history = Notifications::default();
        for i in 0..45 {
            history.record(&i.to_string(), Instant::now());
        }
        assert_eq!(history.messages.len(), 40);
        assert_eq!(history.messages.front().unwrap().0, "44");
        assert_eq!(history.messages.back().unwrap().0, "5");
    }
}
