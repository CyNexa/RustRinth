//! Title-bar download popover. Its contents never participate in page layout.

use egui::{Align, CornerRadius, Frame, Layout, Margin, Stroke, Ui, vec2};

use crate::ui::components;
use crate::ui::icons::{self, IconKind};
use crate::ui::theme::Palette;

/// Live state for the currently active background job.
#[derive(Debug, Clone, Default)]
pub struct DownloadJobState {
    pub active: bool,
    pub last_result: Option<(bool, String)>,
    pub label: String,
    pub progress: f32,
    pub status_text: String,
    pub downloaded_bytes: Option<u64>,
    pub total_bytes: Option<u64>,
    pub files_done: Option<usize>,
    pub files_total: Option<usize>,
}

impl DownloadJobState {
    pub fn start(&mut self, label: impl Into<String>, status: impl Into<String>) {
        self.active = true;
        self.last_result = None;
        self.label = label.into();
        self.progress = 0.0;
        self.status_text = status.into();
        self.downloaded_bytes = None;
        self.total_bytes = None;
        self.files_done = None;
        self.files_total = None;
    }

    pub fn set_bytes(&mut self, label: impl Into<String>, done: u64, total: Option<u64>) {
        if !self.active {
            return;
        }
        self.label = label.into();
        self.downloaded_bytes = Some(done);
        self.total_bytes = total;
        self.files_done = None;
        self.files_total = None;
        self.progress = match total {
            Some(t) if t > 0 => (done as f32 / t as f32).clamp(0.0, 1.0),
            _ => 0.0,
        };
    }

    pub fn set_files(&mut self, label: impl Into<String>, done: usize, total: usize) {
        if !self.active {
            return;
        }
        self.label = label.into();
        self.files_done = Some(done);
        self.files_total = Some(total);
        self.downloaded_bytes = None;
        self.total_bytes = None;
        self.progress = if total > 0 {
            (done as f32 / total as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };
    }

    pub fn set_status(&mut self, status: impl Into<String>) {
        if !self.active {
            return;
        }
        self.status_text = status.into();
        self.progress = 0.0;
        self.downloaded_bytes = None;
        self.total_bytes = None;
        self.files_done = None;
        self.files_total = None;
    }

    pub fn finish(&mut self, success: bool, message: impl Into<String>) {
        self.last_result = Some((success, message.into()));
        self.active = false;
        self.progress = if success { 1.0 } else { 0.0 };
        self.downloaded_bytes = None;
        self.total_bytes = None;
        self.files_done = None;
        self.files_total = None;
    }
}

/// Formats a byte count into a short human-readable string (e.g., `"4.2 MB"`).
pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;

    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

pub fn widget(button: &egui::Response, ui: &Ui, state: &DownloadJobState, p: &Palette, phase: f32) {
    if state.active {
        let rect = button.rect.shrink(3.0);
        let extent = if state.progress > 0.0 {
            state.progress
        } else {
            0.28
        };
        let start = if state.progress > 0.0 { 0.0 } else { phase };
        let points = (0..=32)
            .map(|n| {
                let angle = std::f32::consts::TAU * (start + extent * n as f32 / 32.0 - 0.25);
                rect.center() + egui::Vec2::angled(angle) * rect.width() * 0.5
            })
            .collect();
        ui.painter()
            .add(egui::Shape::line(points, Stroke::new(1.7, p.accent)));
    }
    egui::Popup::from_toggle_button_response(button)
        .align(egui::RectAlign::BOTTOM_END)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .frame(
            Frame::popup(ui.style())
                .inner_margin(14)
                .fill(p.bg_elevated),
        )
        .show(|ui| {
            ui.set_width(356.0);
            ui.horizontal(|ui| {
                ui.label(components::section_heading("Downloads", p));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if components::icon_btn(
                        ui,
                        IconKind::Close,
                        24.0,
                        false,
                        true,
                        "Close",
                        p,
                        true,
                    )
                    .clicked()
                    {
                        ui.close();
                    }
                });
            });
            if state.active {
                show(ui, state, p, true, phase);
            } else if let Some((success, message)) = &state.last_result {
                components::badge(
                    ui,
                    if *success { "Completed" } else { "Failed" },
                    if *success { p.accent } else { p.danger },
                );
                egui::ScrollArea::vertical()
                    .max_height(150.0)
                    .show(ui, |ui| {
                        ui.add(egui::Label::new(components::muted_text(message, 13.0, p)).wrap());
                    });
            } else {
                ui.label(components::muted_text(
                    "No active downloads or installs.",
                    13.0,
                    p,
                ));
            }
        });
}

fn show(ui: &mut Ui, state: &DownloadJobState, p: &Palette, has_icons: bool, shimmer_phase: f32) {
    let indeterminate = state.total_bytes.unwrap_or(0) == 0 && state.files_total.unwrap_or(0) == 0;

    let metric = if let (Some(done), Some(total)) = (state.files_done, state.files_total) {
        format!("{done} / {total} files")
    } else if let Some(done) = state.downloaded_bytes {
        match state.total_bytes {
            Some(total) if total > 0 => format!("{} / {}", format_bytes(done), format_bytes(total)),
            _ => format_bytes(done),
        }
    } else if indeterminate {
        "Working...".to_string()
    } else {
        format!("{:.0}%", state.progress * 100.0)
    };

    Frame::new()
        .fill(p.bg_card)
        .stroke(Stroke::new(1.0, Palette::tint(p.accent, 140)))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                icons::icon_widget(ui, IconKind::Download, 14.0, p.accent, has_icons);
                ui.add(
                    egui::Label::new(components::semibold_text(
                        &state.label,
                        13.0,
                        p.text_primary,
                    ))
                    .truncate(),
                );
            });
            ui.horizontal(|ui| {
                ui.label(components::muted_text(metric, 12.0, p));
                if !indeterminate {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        components::badge(ui, format!("{:.0}%", state.progress * 100.0), p.accent);
                    });
                }
            });
            ui.add_space(4.0);
            let bar_w = ui.available_width();
            if indeterminate {
                let (rect, _) = ui.allocate_exact_size(vec2(bar_w, 6.0), egui::Sense::hover());
                ui.painter()
                    .rect_filled(rect, CornerRadius::same(3), p.bg_input);
                let seg_w = (bar_w * 0.28).max(40.0);
                let x = rect.left() + (bar_w + seg_w) * shimmer_phase - seg_w;
                let seg = egui::Rect::from_min_max(
                    egui::pos2(x.max(rect.left()), rect.top()),
                    egui::pos2((x + seg_w).min(rect.right()), rect.bottom()),
                );
                if seg.width() > 0.0 {
                    ui.painter()
                        .rect_filled(seg, CornerRadius::same(3), p.accent);
                }
            } else {
                let (rect, _) = ui.allocate_exact_size(vec2(bar_w, 6.0), egui::Sense::hover());
                ui.painter()
                    .rect_filled(rect, CornerRadius::same(3), p.bg_input);
                let fill_w = bar_w * state.progress.clamp(0.0, 1.0);
                if fill_w > 1.0 {
                    let fill_rect = egui::Rect::from_min_size(rect.min, vec2(fill_w, 6.0));
                    ui.painter()
                        .rect_filled(fill_rect, CornerRadius::same(3), p.accent);
                }
            }
            if !state.status_text.is_empty() {
                ui.add_space(3.0);
                ui.add(
                    egui::Label::new(components::muted_text(&state.status_text, 12.0, p))
                        .truncate(),
                );
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_switches_units_and_ignores_late_updates() {
        let mut job = DownloadJobState::default();
        job.start("Pack", "Preparing");
        job.set_bytes("Archive", 50, Some(100));
        assert_eq!(job.progress, 0.5);
        job.set_files("Mods", 3, 4);
        assert_eq!(job.downloaded_bytes, None);
        assert_eq!(job.progress, 0.75);
        job.set_status("Unpacking");
        assert_eq!(job.files_total, None);
        assert_eq!(job.progress, 0.0);
        job.finish(false, "Network error");
        job.set_bytes("Late", 1, None);
        job.set_status("Late");
        assert!(!job.active);
        assert_eq!(job.last_result, Some((false, "Network error".into())));
        job.start("Retry", "Connecting");
        assert!(job.last_result.is_none());
    }

    #[test]
    fn popup_does_not_move_page_during_install() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let p = Palette::for_theme(Default::default());
        let render = |job: &DownloadJobState, click: bool| {
            let mut page = egui::Rect::NOTHING;
            let pos = egui::pos2(14.0, 14.0);
            let mut input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(960., 620.),
                )),
                ..Default::default()
            };
            if click {
                input.events.push(egui::Event::PointerMoved(pos));
                for pressed in [true, false] {
                    input.events.push(egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    });
                }
            }
            let out = ctx.run_ui(input, |ui| {
                let (_, button) = ui.allocate_exact_size(vec2(28., 28.), egui::Sense::click());
                widget(&button, ui, job, &p, 0.4);
                page = ui.available_rect_before_wrap();
            });
            let visible = out.shapes.iter().any(
                |s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.job.text == "3 / 4 files"),
            );
            (page, visible)
        };
        let mut job = DownloadJobState::default();
        let (page, _) = render(&job, false);
        job.start("Install", "Downloading");
        job.set_files("Mods", 3, 4);
        assert_eq!(render(&job, true).0, page);
        assert_eq!(render(&job, false), (page, true));
        job.finish(true, "Installed");
        assert_eq!(render(&job, false), (page, false));
    }
}
