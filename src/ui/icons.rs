//! Icon rendering backed by the Phosphor Regular icon font, plus RustRinth's
//! custom brand mark and procedural instance artwork.

use std::f32::consts::{FRAC_PI_2, PI};

use egui::{
    Color32, CornerRadius, FontId, Image, Painter, Rect, Response, Sense, Stroke, TextureHandle,
    Ui, pos2, vec2,
};

use crate::ui::theme::{self, Palette};

/// Crisp UI icon identifiers shared across all RustRinth screens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IconKind {
    BrandMark,
    Play,
    Stop,
    Compass,
    Cube,
    Plus,
    Settings,
    User,
    ChevronLeft,
    ChevronRight,
    SidebarToggle,
    Minimize,
    Maximize,
    Restore,
    Search,
    Bell,
    Folder,
    Download,
    Check,
    Trash,
    Refresh,
    Copy,
    ExternalLink,
    Wrench,
    Heart,
    Image,
    Palette,
    Close,
}

impl IconKind {
    #[cfg(test)]
    pub const ALL: &'static [Self] = &[
        Self::BrandMark,
        Self::Play,
        Self::Stop,
        Self::Compass,
        Self::Cube,
        Self::Plus,
        Self::Settings,
        Self::User,
        Self::ChevronLeft,
        Self::ChevronRight,
        Self::SidebarToggle,
        Self::Minimize,
        Self::Maximize,
        Self::Restore,
        Self::Search,
        Self::Bell,
        Self::Folder,
        Self::Download,
        Self::Check,
        Self::Trash,
        Self::Refresh,
        Self::Copy,
        Self::ExternalLink,
        Self::Wrench,
        Self::Heart,
        Self::Image,
        Self::Palette,
        Self::Close,
    ];

    /// Codepoints from Phosphor Icons Regular (MIT, see `assets/Phosphor-LICENSE.txt`).
    fn glyph(self) -> Option<char> {
        Some(match self {
            Self::BrandMark => return None,
            Self::Play => '\u{e3d0}',
            Self::Stop => '\u{e46c}',
            Self::Compass => '\u{e1c8}',
            Self::Cube => '\u{e1da}',
            Self::Plus => '\u{e3d4}',
            Self::Settings => '\u{e270}',
            Self::User => '\u{e4c2}',
            Self::ChevronLeft => '\u{e138}',
            Self::ChevronRight => '\u{e13a}',
            Self::SidebarToggle => '\u{ec24}',
            Self::Minimize => '\u{e32a}',
            Self::Maximize => '\u{e45e}',
            Self::Restore => '\u{e1ca}',
            Self::Search => '\u{e30c}',
            Self::Bell => '\u{e0ce}',
            Self::Folder => '\u{e24a}',
            Self::Download => '\u{e20c}',
            Self::Check => '\u{e182}',
            Self::Trash => '\u{e4a6}',
            Self::Refresh => '\u{e094}',
            Self::Copy => '\u{e1ca}',
            Self::ExternalLink => '\u{e5de}',
            Self::Wrench => '\u{e5d4}',
            Self::Heart => '\u{e2a8}',
            Self::Image => '\u{e2ca}',
            Self::Palette => '\u{e6c8}',
            Self::Close => '\u{e4f6}',
        })
    }
}

/// Allocates a square icon widget and paints it centered.
pub fn icon_widget(
    ui: &mut Ui,
    kind: IconKind,
    size: f32,
    color: Color32,
    has_icons: bool,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    if ui.is_rect_visible(rect) {
        paint_icon(ui.painter(), rect, kind, color, has_icons);
    }
    response
}

/// Paints an icon from the Phosphor font, centered on its visible glyph bounds.
pub fn paint_icon(painter: &Painter, rect: Rect, kind: IconKind, color: Color32, _has_icons: bool) {
    if kind == IconKind::BrandMark {
        paint_brand_mark(painter, rect, color);
        return;
    }
    let Some(glyph) = kind.glyph() else {
        return;
    };
    let side = rect.width().min(72.0).min(rect.height().max(1.0));
    // Slightly oversize the em box so glyphs fill the allocated icon area evenly.
    let font = FontId::new(side.max(8.0) * 1.08, theme::icon_family());
    let galley = painter.layout_no_wrap(glyph.to_string(), font, color);
    let bounds = galley.mesh_bounds;
    let visual_center = if bounds.width() > 0.0 && bounds.height() > 0.0 {
        bounds.center()
    } else {
        pos2(galley.size().x * 0.5, galley.size().y * 0.5)
    };
    let pos = rect.center() - visual_center.to_vec2();
    painter.galley(pos, galley, color);
}

/// Paints a custom image or a built-in, loader-independent block illustration.
/// The instance ID keeps the artwork consistent across screens and renames.
pub fn paint_instance_icon(
    ui: &Ui,
    rect: Rect,
    texture: Option<&TextureHandle>,
    instance_id: &str,
    radius: u8,
) {
    if !ui.is_rect_visible(rect) {
        return;
    }
    let radius = CornerRadius::same(radius);
    if let Some(texture) = texture {
        let [width, height] = texture.resolution();
        let ratio = width as f32 / height as f32;
        // Crop from the center so rectangular pictures never stretch into a square.
        let uv =
            Rect::from_center_size(pos2(0.5, 0.5), vec2(ratio.recip().min(1.0), ratio.min(1.0)));
        Image::from_texture((texture.id(), rect.size()))
            .corner_radius(radius)
            .uv(uv)
            .paint_at(ui, rect);
        return;
    }

    const BLOCK_COLORS: [Color32; 8] = [
        Color32::from_rgb(71, 202, 139),
        Color32::from_rgb(101, 172, 245),
        Color32::from_rgb(230, 161, 83),
        Color32::from_rgb(183, 140, 245),
        Color32::from_rgb(231, 127, 154),
        Color32::from_rgb(72, 196, 202),
        Color32::from_rgb(207, 183, 80),
        Color32::from_rgb(244, 127, 98),
    ];
    let seed = instance_id.bytes().fold(0_u32, |seed, byte| {
        seed.wrapping_mul(31).wrapping_add(u32::from(byte))
    });
    let accent = BLOCK_COLORS[(seed as usize) % BLOCK_COLORS.len()];
    let background = Palette::blend(Color32::from_rgb(18, 23, 34), accent, 0.26);
    let painter = ui.painter();
    painter.rect_filled(rect, radius, background);

    let center = rect.center();
    let scale = rect.width() * 0.5;
    let point = |x, y| center + vec2(x, y) * scale;
    let top = point(0.0, -0.72);
    let left = point(-0.66, -0.37);
    let right = point(0.66, -0.37);
    let front = point(0.0, -0.02);
    let depth = vec2(0.0, scale * 0.63);
    let face = |corners: [egui::Pos2; 4], color| {
        painter.add(egui::Shape::convex_polygon(
            corners.to_vec(),
            color,
            Stroke::NONE,
        ));
    };
    face(
        [
            point(-0.78, 0.48),
            point(-0.04, 0.26),
            point(0.79, 0.49),
            point(0.04, 0.78),
        ],
        Color32::from_black_alpha(65),
    );
    face([left, front, front + depth, left + depth], accent);
    face(
        [front, right, right + depth, front + depth],
        Palette::blend(accent, Color32::BLACK, 0.28),
    );
    let top_color = Palette::blend(accent, Color32::WHITE, 0.40);
    face([top, right, front, left], top_color);

    // Two inlaid tiles on the top face give the block an illustrated, pixel-like detail.
    let tile_point = |u, v| top + (right - top) * u + (left - top) * v;
    for (u, v, color) in [
        (0.19, 0.18, Palette::blend(top_color, Color32::WHITE, 0.44)),
        (0.54, 0.52, Palette::blend(top_color, accent, 0.55)),
    ] {
        let edge = 0.23;
        face(
            [
                tile_point(u, v),
                tile_point(u + edge, v),
                tile_point(u + edge, v + edge),
                tile_point(u, v + edge),
            ],
            color,
        );
    }
}

fn paint_brand_mark(painter: &Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let r = rect.width().min(rect.height()) * 0.45;
    let stroke_w = (r * 0.17).clamp(1.4, 2.6);
    let mut pts = Vec::with_capacity(6);
    for i in 0..6 {
        let a = (i as f32) * (PI / 3.0) - FRAC_PI_2;
        pts.push(pos2(c.x + r * a.cos(), c.y + r * a.sin()));
    }
    painter.add(egui::Shape::closed_line(pts, Stroke::new(stroke_w, color)));

    let s = r * 0.46;
    let rs = Stroke::new(stroke_w * 0.95, color);
    let x0 = c.x - s * 0.50;
    let x1 = c.x + s * 0.44;
    let y0 = c.y - s * 0.78;
    let ym = c.y + s * 0.04;
    let y1 = c.y + s * 0.78;
    painter.add(egui::Shape::line(
        vec![
            pos2(x0, y1),
            pos2(x0, y0),
            pos2(x1, y0),
            pos2(x1, ym),
            pos2(x0, ym),
        ],
        rs,
    ));
    painter.line_segment([pos2(c.x - s * 0.04, ym), pos2(c.x + s * 0.54, y1)], rs);
}

/// Decodes the embedded Windows `.ico` emblem into native `egui::IconData`.
pub fn window_icon_data() -> Option<egui::IconData> {
    const ICON_BYTES: &[u8] = include_bytes!("../../assets/rustrinth.ico");
    let img = image::load_from_memory(ICON_BYTES).ok()?.to_rgba8();
    let (width, height) = img.dimensions();
    Some(egui::IconData {
        rgba: img.into_raw(),
        width,
        height,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_icons_paint_from_the_icon_pack_and_window_icon_decodes() {
        assert!(!IconKind::ALL.is_empty());
        let icon = window_icon_data().expect("embedded rustrinth.ico should decode");
        assert!(icon.width > 0 && icon.height > 0);
        assert_eq!(icon.rgba.len(), (icon.width * icon.height * 4) as usize);

        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(720.0, 72.0))),
                ..Default::default()
            },
            |ui| {
                for &kind in IconKind::ALL {
                    let (rect, _) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
                    paint_icon(ui.painter(), rect, kind, Color32::WHITE, false);
                }
            },
        );
        let glyphs: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some(&text.galley),
                _ => None,
            })
            .collect();
        assert_eq!(glyphs.len(), IconKind::ALL.len() - 1);
        for galley in glyphs {
            assert_eq!(
                galley.job.sections[0].format.font_id.family,
                theme::icon_family()
            );
        }
    }
}
