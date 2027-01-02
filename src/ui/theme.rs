//! RustRinth's Dark and OLED themes, Inter typography, and egui visuals.

use std::fmt;
use std::sync::Arc;

use egui::epaint::Shadow;
use egui::{Color32, CornerRadius, FontData, FontDefinitions, FontFamily, Margin, Stroke, Visuals};

/// User-selectable color theme persisted in SQLite (`settings.theme`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AppTheme {
    #[default]
    Dark,
    Oled,
}

impl AppTheme {
    pub const ALL: &'static [Self] = &[Self::Dark, Self::Oled];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Oled => "oled",
        }
    }

    pub fn from_str_lossy(value: &str) -> Self {
        if value.trim().eq_ignore_ascii_case("oled") {
            Self::Oled
        } else {
            Self::Dark
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Dark => "Dark",
            Self::Oled => "OLED Black",
        }
    }
}

impl fmt::Display for AppTheme {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.display_name())
    }
}

/// Complete semantic color palette for a theme.
#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub bg_chrome: Color32,
    pub bg_canvas: Color32,
    pub bg_sidebar: Color32,
    pub bg_card: Color32,
    pub bg_card_hover: Color32,
    pub bg_elevated: Color32,
    pub bg_input: Color32,
    pub bg_terminal: Color32,
    pub border_subtle: Color32,
    pub border_strong: Color32,
    pub text_primary: Color32,
    pub text_secondary: Color32,
    pub text_muted: Color32,
    pub accent: Color32,
    pub accent_hover: Color32,
    pub accent_pressed: Color32,
    pub accent_contrast: Color32,
    pub danger: Color32,
    pub danger_hover: Color32,
    pub amber: Color32,
    pub orange: Color32,
    pub blue: Color32,
    pub purple: Color32,
}

impl Palette {
    pub fn for_theme(theme: AppTheme) -> Self {
        match theme {
            AppTheme::Dark => Self {
                bg_chrome: Color32::from_rgb(0x27, 0x29, 0x2E),
                bg_canvas: Color32::from_rgb(0x16, 0x18, 0x1C),
                bg_sidebar: Color32::from_rgb(0x1B, 0x1E, 0x24),
                bg_card: Color32::from_rgb(0x27, 0x29, 0x2E),
                bg_card_hover: Color32::from_rgb(0x34, 0x36, 0x3C),
                bg_elevated: Color32::from_rgb(0x34, 0x36, 0x3C),
                bg_input: Color32::from_rgb(0x1D, 0x1F, 0x23),
                bg_terminal: Color32::from_rgb(0x0D, 0x0F, 0x12),
                border_subtle: Color32::from_rgb(0x36, 0x3C, 0x47),
                border_strong: Color32::from_rgb(0x52, 0x59, 0x66),
                text_primary: Color32::WHITE,
                text_secondary: Color32::from_rgb(0xB0, 0xBA, 0xC5),
                text_muted: Color32::from_rgb(0x9A, 0xA3, 0xB2),
                accent: Color32::from_rgb(0x1B, 0xD9, 0x6A),
                accent_hover: Color32::from_rgb(0x34, 0xE6, 0x7E),
                accent_pressed: Color32::from_rgb(0x12, 0xB8, 0x57),
                accent_contrast: Color32::from_rgb(0x06, 0x13, 0x0A),
                danger: Color32::from_rgb(0xFF, 0x49, 0x6E),
                danger_hover: Color32::from_rgb(0xFF, 0x6B, 0x88),
                amber: Color32::from_rgb(0xFA, 0xCC, 0x15),
                orange: Color32::from_rgb(0xFF, 0xA3, 0x47),
                blue: Color32::from_rgb(0x4F, 0x9C, 0xFF),
                purple: Color32::from_rgb(0xC7, 0x8A, 0xFF),
            },
            AppTheme::Oled => Self {
                bg_chrome: Color32::from_rgb(0x00, 0x00, 0x00),
                bg_canvas: Color32::from_rgb(0x05, 0x05, 0x07),
                bg_sidebar: Color32::from_rgb(0x0A, 0x0D, 0x13),
                bg_card: Color32::from_rgb(0x0D, 0x0E, 0x12),
                bg_card_hover: Color32::from_rgb(0x14, 0x16, 0x1C),
                bg_elevated: Color32::from_rgb(0x18, 0x1A, 0x22),
                bg_input: Color32::from_rgb(0x08, 0x09, 0x0C),
                bg_terminal: Color32::from_rgb(0x03, 0x03, 0x04),
                border_subtle: Color32::from_rgb(0x2C, 0x32, 0x3E),
                border_strong: Color32::from_rgb(0x47, 0x4F, 0x60),
                text_primary: Color32::from_rgb(0xF6, 0xF8, 0xFA),
                text_secondary: Color32::from_rgb(0xB4, 0xBC, 0xC8),
                text_muted: Color32::from_rgb(0x98, 0xA1, 0xAF),
                accent: Color32::from_rgb(0x1B, 0xD9, 0x6A),
                accent_hover: Color32::from_rgb(0x34, 0xE6, 0x7E),
                accent_pressed: Color32::from_rgb(0x12, 0xB8, 0x57),
                accent_contrast: Color32::from_rgb(0x04, 0x10, 0x08),
                danger: Color32::from_rgb(0xFF, 0x49, 0x6E),
                danger_hover: Color32::from_rgb(0xFF, 0x6B, 0x88),
                amber: Color32::from_rgb(0xFA, 0xCC, 0x15),
                orange: Color32::from_rgb(0xFF, 0xA3, 0x47),
                blue: Color32::from_rgb(0x4F, 0x9C, 0xFF),
                purple: Color32::from_rgb(0xC7, 0x8A, 0xFF),
            },
        }
    }

    pub fn tint(color: Color32, alpha: u8) -> Color32 {
        Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha)
    }

    pub fn blend(a: Color32, b: Color32, t: f32) -> Color32 {
        let t = t.clamp(0.0, 1.0);
        let inv = 1.0 - t;
        Color32::from_rgba_unmultiplied(
            (a.r() as f32 * inv + b.r() as f32 * t).round() as u8,
            (a.g() as f32 * inv + b.g() as f32 * t).round() as u8,
            (a.b() as f32 * inv + b.b() as f32 * t).round() as u8,
            (a.a() as f32 * inv + b.a() as f32 * t).round() as u8,
        )
    }
}

/// Returns the signature platform color for a Minecraft mod loader.
pub fn loader_color(loader: &str) -> Color32 {
    match loader.trim().to_ascii_lowercase().as_str() {
        "fabric" => Color32::from_rgb(0xDB, 0xB6, 0x9B),
        "quilt" => Color32::from_rgb(0xC7, 0x96, 0xF9),
        "forge" => Color32::from_rgb(0x95, 0x9E, 0xEF),
        "neoforge" | "neo" => Color32::from_rgb(0xF9, 0x9E, 0x6B),
        _ => Color32::from_rgb(0x1B, 0xD9, 0x6A),
    }
}

/// Returns the signature accent color for a Modrinth project type.
pub fn project_type_color(project_type: &str, palette: &Palette) -> Color32 {
    match project_type.trim().to_ascii_lowercase().as_str() {
        "mod" => palette.accent,
        "shader" | "shaderpack" => palette.purple,
        "resourcepack" | "resource_pack" => palette.blue,
        "modpack" => palette.orange,
        _ => palette.text_secondary,
    }
}

/// Bold/semibold font family name registered by [`install_fonts`].
pub fn semibold_family() -> FontFamily {
    FontFamily::Name("semibold".into())
}

/// Phosphor icon font family registered by [`install_fonts`].
pub fn icon_family() -> FontFamily {
    FontFamily::Name("icons".into())
}

/// Loads Inter for UI text and Phosphor for a consistent icon family.
pub fn install_fonts(ctx: &egui::Context) -> bool {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(
        "inter_regular".to_owned(),
        Arc::new(FontData::from_static(include_bytes!(
            "../../assets/Inter-Regular.otf"
        ))),
    );
    fonts.font_data.insert(
        "inter_semibold".to_owned(),
        Arc::new(FontData::from_static(include_bytes!(
            "../../assets/Inter-SemiBold.otf"
        ))),
    );
    let proportional = fonts.families.entry(FontFamily::Proportional).or_default();
    proportional.insert(0, "inter_regular".to_owned());
    let mut semibold = proportional.clone();
    semibold.insert(0, "inter_semibold".to_owned());
    fonts.families.insert(semibold_family(), semibold);
    fonts.font_data.insert(
        "phosphor_icons".to_owned(),
        Arc::new(FontData::from_static(include_bytes!(
            "../../assets/Phosphor.ttf"
        ))),
    );
    fonts
        .families
        .insert(icon_family(), vec!["phosphor_icons".to_owned()]);

    #[cfg(target_os = "windows")]
    {
        let load_font = |path: &str| -> Option<Arc<FontData>> {
            std::fs::read(path)
                .ok()
                .map(|bytes| Arc::new(FontData::from_owned(bytes)))
        };

        if let Some(data) = load_font(r"C:\Windows\Fonts\CascadiaMono.ttf")
            .or_else(|| load_font(r"C:\Windows\Fonts\consola.ttf"))
        {
            fonts.font_data.insert("mono_ui".to_owned(), data);
            fonts
                .families
                .entry(FontFamily::Monospace)
                .or_default()
                .insert(0, "mono_ui".to_owned());
        }
    }

    ctx.set_fonts(fonts);
    false
}

/// Applies the launcher spacing, typography and colors to `egui`.
pub fn apply_theme(ctx: &egui::Context, theme: AppTheme) {
    let p = Palette::for_theme(theme);
    let mut visuals = Visuals::dark();

    visuals.dark_mode = true;
    visuals.panel_fill = p.bg_canvas;
    visuals.window_fill = p.bg_elevated;
    visuals.window_stroke = Stroke::new(1.0, p.border_strong);
    visuals.window_corner_radius = CornerRadius::same(14);
    visuals.window_shadow = Shadow {
        offset: [0, 12],
        blur: 32,
        spread: 0,
        color: Color32::from_black_alpha(150),
    };
    visuals.popup_shadow = Shadow {
        offset: [0, 6],
        blur: 18,
        spread: 0,
        color: Color32::from_black_alpha(130),
    };
    visuals.extreme_bg_color = p.bg_input;
    visuals.faint_bg_color = p.bg_card;
    visuals.hyperlink_color = p.accent;
    visuals.warn_fg_color = p.amber;
    visuals.error_fg_color = p.danger;

    visuals.selection.bg_fill = Palette::tint(p.accent, 64);
    visuals.selection.stroke = Stroke::new(1.0, p.accent);

    visuals.widgets.noninteractive.bg_fill = p.bg_card;
    visuals.widgets.noninteractive.weak_bg_fill = p.bg_card;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.border_subtle);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, p.text_secondary);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(10);

    visuals.widgets.inactive.bg_fill = p.bg_input;
    visuals.widgets.inactive.weak_bg_fill = p.bg_card;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, p.border_subtle);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, p.text_primary);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(10);

    visuals.widgets.hovered.bg_fill = p.bg_card_hover;
    visuals.widgets.hovered.weak_bg_fill = p.bg_card_hover;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, p.border_strong);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, p.text_primary);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(10);

    visuals.widgets.active.bg_fill = p.bg_elevated;
    visuals.widgets.active.weak_bg_fill = p.bg_elevated;
    visuals.widgets.active.bg_stroke = Stroke::new(1.5, p.accent);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, p.text_primary);
    visuals.widgets.active.corner_radius = CornerRadius::same(10);

    visuals.widgets.open.bg_fill = p.bg_elevated;
    visuals.widgets.open.weak_bg_fill = p.bg_elevated;
    visuals.widgets.open.bg_stroke = Stroke::new(1.5, p.accent);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0, p.text_primary);
    visuals.widgets.open.corner_radius = CornerRadius::same(10);

    let mut style = (*ctx.global_style()).clone();
    style.visuals = visuals;
    style.animation_time = 0.14;
    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.spacing.button_padding = egui::vec2(12.0, 7.0);
    style.spacing.window_margin = Margin::same(16);
    style.spacing.menu_margin = Margin::same(6);
    style.spacing.interact_size = egui::vec2(34.0, 34.0);
    style
        .text_styles
        .insert(egui::TextStyle::Body, egui::FontId::proportional(15.0));
    style
        .text_styles
        .insert(egui::TextStyle::Button, egui::FontId::proportional(14.0));

    // Thin floating scrollbars live in a reserved right-hand gutter so they
    // line up with the outer edge instead of overlapping cards and borders.
    let mut scroll = egui::style::ScrollStyle::floating();
    scroll.bar_width = 6.0;
    scroll.floating_width = 4.0;
    scroll.handle_min_length = 32.0;
    scroll.bar_outer_margin = 3.0;
    scroll.floating_allocated_width = 14.0;
    scroll.dormant_handle_opacity = 0.3;
    scroll.active_handle_opacity = 0.6;
    scroll.interact_handle_opacity = 1.0;
    style.spacing.scroll = scroll;

    ctx.set_global_style(style);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_theme_roundtrip_and_palettes_differ() {
        assert_eq!(AppTheme::from_str_lossy("oled"), AppTheme::Oled);
        assert_eq!(AppTheme::from_str_lossy("OLED"), AppTheme::Oled);
        assert_eq!(AppTheme::from_str_lossy("dark"), AppTheme::Dark);
        assert_eq!(AppTheme::from_str_lossy("unknown"), AppTheme::Dark);
        assert_eq!(AppTheme::Dark.as_str(), "dark");
        assert_eq!(AppTheme::Oled.as_str(), "oled");

        let dark = Palette::for_theme(AppTheme::Dark);
        let oled = Palette::for_theme(AppTheme::Oled);
        assert_ne!(dark.bg_canvas, oled.bg_canvas);
        assert_eq!(oled.bg_chrome, Color32::BLACK);
    }
}
