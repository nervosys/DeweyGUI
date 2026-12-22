//! Egui/eframe backend for Dewey.
//!
//! Provides GPU-accelerated rendering via egui/wgpu through the [`Painter`]
//! trait. This module is only available with the "egui-backend" feature.

use crate::core::style::{FontWeight, TextStyle};
use crate::core::{Color, Position, Rect, Size};
use crate::paint::{ImageData, Painter};

// ---------------------------------------------------------------------------
// EguiPainter — implements the Painter trait via egui's drawing API
// ---------------------------------------------------------------------------

/// A [`Painter`] implementation backed by egui's GPU-accelerated renderer.
pub struct EguiPainter {
    painter: egui::Painter,
    clip_stack: Vec<egui::Rect>,
    faces: Faces,
}

/// The font family an application registers its bold face under. With it,
/// bold text is set in that face rather than imitated.
pub const BOLD_FAMILY: &str = "dewey-bold";
/// The family for an italic face. Without it, italic is the regular face
/// slanted.
pub const ITALIC_FAMILY: &str = "dewey-italic";
/// The family for a bold italic face.
pub const BOLD_ITALIC_FAMILY: &str = "dewey-bold-italic";

/// Which of the styled families the context has.
#[derive(Clone, Copy, Default)]
struct Faces {
    bold: bool,
    italic: bool,
    bold_italic: bool,
}

impl EguiPainter {
    /// Create a new painter for the given egui context.
    pub fn new(ctx: &egui::Context) -> Self {
        let layer_id = egui::LayerId::new(egui::Order::Middle, egui::Id::new("dewey_painter"));
        let clip_rect = ctx.screen_rect();
        let painter = egui::Painter::new(ctx.clone(), layer_id, clip_rect);
        let families = ctx.fonts(|fonts| fonts.families());
        let has = |name: &str| {
            families
                .iter()
                .any(|family| matches!(family, egui::FontFamily::Name(n) if &**n == name))
        };
        Self {
            painter,
            clip_stack: vec![clip_rect],
            faces: Faces {
                bold: has(BOLD_FAMILY),
                italic: has(ITALIC_FAMILY),
                bold_italic: has(BOLD_ITALIC_FAMILY),
            },
        }
    }

    /// The family a style is set in, and what is left to imitate: whether the
    /// run still needs egui's slant, and whether it still needs a second
    /// strike for weight.
    fn face(&self, style: &TextStyle) -> (egui::FontFamily, bool, bool) {
        let named = |name: &str| egui::FontFamily::Name(name.into());
        match (is_bold(style), style.italic) {
            (true, true) if self.faces.bold_italic => (named(BOLD_ITALIC_FAMILY), false, false),
            (true, true) if self.faces.bold => (named(BOLD_FAMILY), true, false),
            (true, true) if self.faces.italic => (named(ITALIC_FAMILY), false, true),
            (true, false) if self.faces.bold => (named(BOLD_FAMILY), false, false),
            (false, true) if self.faces.italic => (named(ITALIC_FAMILY), false, false),
            (bold, italic) => (egui::FontFamily::Proportional, italic, bold),
        }
    }

    /// One unwrapped run in the style's face, size and slant, and whether it
    /// must be struck twice for weight.
    fn layout_job(
        &self,
        text: &str,
        style: &TextStyle,
        color: egui::Color32,
    ) -> (egui::text::LayoutJob, bool) {
        let (family, slant, strike) = self.face(style);
        let job = egui::text::LayoutJob::single_section(
            text.to_string(),
            egui::TextFormat {
                font_id: egui::FontId::new(style.font_size, family),
                color,
                italics: slant,
                ..Default::default()
            },
        );
        (job, strike)
    }
}

fn to_egui_rect(r: Rect) -> egui::Rect {
    egui::Rect::from_min_size(egui::pos2(r.x, r.y), egui::vec2(r.width, r.height))
}

fn to_egui_color(c: Color) -> egui::Color32 {
    egui::Color32::from_rgba_unmultiplied(
        (c.r * 255.0) as u8,
        (c.g * 255.0) as u8,
        (c.b * 255.0) as u8,
        (c.a * 255.0) as u8,
    )
}

/// How far apart the two strikes of a bold glyph are, in points. egui ships no
/// bold face, so without one registered under [`BOLD_FAMILY`] bold is the
/// regular face painted twice.
const BOLD_OFFSET: f32 = 0.5;

fn is_bold(style: &TextStyle) -> bool {
    matches!(
        style.weight,
        FontWeight::SemiBold | FontWeight::Bold | FontWeight::ExtraBold
    )
}

impl Painter for EguiPainter {
    fn fill_rect(&mut self, rect: Rect, color: Color, corner_radius: f32) {
        self.painter
            .rect_filled(to_egui_rect(rect), corner_radius, to_egui_color(color));
    }

    fn stroke_rect(&mut self, rect: Rect, color: Color, width: f32, corner_radius: f32) {
        self.painter.rect_stroke(
            to_egui_rect(rect),
            corner_radius,
            egui::Stroke::new(width, to_egui_color(color)),
            egui::StrokeKind::Inside,
        );
    }

    fn fill_circle(&mut self, center: Position, radius: f32, color: Color) {
        self.painter
            .circle_filled(egui::pos2(center.x, center.y), radius, to_egui_color(color));
    }

    fn stroke_circle(&mut self, center: Position, radius: f32, color: Color, width: f32) {
        self.painter.circle_stroke(
            egui::pos2(center.x, center.y),
            radius,
            egui::Stroke::new(width, to_egui_color(color)),
        );
    }

    fn line(&mut self, from: Position, to: Position, color: Color, width: f32) {
        self.painter.line_segment(
            [egui::pos2(from.x, from.y), egui::pos2(to.x, to.y)],
            egui::Stroke::new(width, to_egui_color(color)),
        );
    }

    fn text(&mut self, pos: Position, text: &str, style: &TextStyle) {
        let color = to_egui_color(style.color);
        let (job, strike) = self.layout_job(text, style, color);
        let galley = self.painter.layout_job(job);
        // On the device pixel grid. A widget centring its label computes a
        // fractional position, and text set between two rows of pixels is
        // blended across both and reads soft.
        let ppp = self.painter.ctx().pixels_per_point();
        let at = egui::pos2((pos.x * ppp).round() / ppp, (pos.y * ppp).round() / ppp);
        if strike {
            let again = at + egui::vec2(BOLD_OFFSET, 0.0);
            self.painter.galley(again, galley.clone(), color);
        }
        self.painter.galley(at, galley, color);
    }

    fn measure_text(&self, text: &str, style: &TextStyle) -> Size {
        let (job, strike) = self.layout_job(text, style, egui::Color32::WHITE);
        let galley = self.painter.layout_job(job);
        let extra = if strike { BOLD_OFFSET } else { 0.0 };
        Size::new(galley.size().x + extra, galley.size().y)
    }

    fn push_clip(&mut self, rect: Rect) {
        let egui_rect = to_egui_rect(rect);
        self.clip_stack.push(egui_rect);
        self.painter.set_clip_rect(egui_rect);
    }

    fn pop_clip(&mut self) {
        self.clip_stack.pop();
        if let Some(&clip) = self.clip_stack.last() {
            self.painter.set_clip_rect(clip);
        }
    }

    fn fill_path(&mut self, points: &[Position], color: Color) {
        // egui's convex-polygon primitive is the only filled-path shape it
        // offers. A concave path renders as its convex interpretation rather
        // than being dropped — wrong in detail but visible and in the right
        // place. A proper tessellator is the eventual fix and belongs here.
        if points.len() < 3 {
            return;
        }
        let shape = egui::epaint::PathShape::convex_polygon(
            points.iter().map(|p| egui::pos2(p.x, p.y)).collect(),
            to_egui_color(color),
            egui::Stroke::NONE,
        );
        self.painter.add(shape);
    }

    fn stroke_path(&mut self, points: &[Position], color: Color, width: f32) {
        if points.len() < 2 {
            return;
        }
        // One line shape rather than n segments, so egui mitres the joins
        // instead of leaving a notch at every corner.
        let shape = egui::epaint::PathShape::line(
            points.iter().map(|p| egui::pos2(p.x, p.y)).collect(),
            egui::Stroke::new(width, to_egui_color(color)),
        );
        self.painter.add(shape);
    }

    fn draw_image(&mut self, rect: Rect, image: &ImageData<'_>) {
        if image.width == 0 || image.height == 0 {
            return;
        }
        let size = [image.width as usize, image.height as usize];

        // egui wants exactly width * height * 4 bytes and panics inside
        // `from_rgba_unmultiplied` on a short slice, so pad rather than trust.
        let needed = size[0] * size[1] * 4;
        let pixels = if image.pixels.len() >= needed {
            std::borrow::Cow::Borrowed(&image.pixels[..needed])
        } else {
            let mut padded = image.pixels.to_vec();
            padded.resize(needed, 0);
            std::borrow::Cow::Owned(padded)
        };

        let color_image = egui::ColorImage::from_rgba_unmultiplied(size, &pixels);
        // Keyed by content, so an image redrawn every frame uploads once
        // instead of allocating a fresh texture handle each time.
        let key = format!("dewey_img_{:016x}", content_key(&pixels, image.width));
        let handle =
            self.painter
                .ctx()
                .load_texture(key, color_image, egui::TextureOptions::LINEAR);
        self.painter.image(
            handle.id(),
            to_egui_rect(rect),
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            egui::Color32::WHITE,
        );
    }
}

/// A cheap content key for texture reuse: FNV-1a over a sample of the pixels.
///
/// Hashing every byte of a large scan on every frame would cost more than the
/// upload it saves, so this samples — enough to tell apart the images a
/// document actually contains, not a cryptographic digest.
fn content_key(pixels: &[u8], width: u32) -> u64 {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01B3;

    let mut hash = OFFSET ^ u64::from(width);
    let step = (pixels.len() / 1024).max(1);
    for byte in pixels.iter().step_by(step) {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(PRIME);
    }
    hash ^ pixels.len() as u64
}

// ---------------------------------------------------------------------------
// EguiBackend — window configuration builder
// ---------------------------------------------------------------------------

/// Configuration for the egui backend.
pub struct EguiBackend {
    /// Native options forwarded to eframe.
    pub native_options: eframe::NativeOptions,
}

impl EguiBackend {
    /// Create a backend with default settings.
    pub fn new() -> Self {
        Self {
            native_options: eframe::NativeOptions {
                viewport: egui::ViewportBuilder::default().with_inner_size([800.0, 600.0]),
                vsync: true,
                ..Default::default()
            },
        }
    }

    /// Set the initial window size.
    pub fn with_size(mut self, width: f32, height: f32) -> Self {
        self.native_options.viewport = self
            .native_options
            .viewport
            .with_inner_size([width, height]);
        self
    }

    /// Set the vsync mode.
    pub fn with_vsync(mut self, vsync: bool) -> Self {
        self.native_options.vsync = vsync;
        self
    }

    /// Set whether the window should start maximized.
    pub fn with_maximized(mut self, maximized: bool) -> Self {
        self.native_options.viewport = self.native_options.viewport.with_maximized(maximized);
        self
    }

    /// Set whether the window is resizable.
    pub fn with_resizable(mut self, resizable: bool) -> Self {
        self.native_options.viewport = self.native_options.viewport.with_resizable(resizable);
        self
    }

    /// Set the window title bar visibility.
    pub fn with_decorations(mut self, decorations: bool) -> Self {
        self.native_options.viewport = self.native_options.viewport.with_decorations(decorations);
        self
    }

    /// Set transparent window background.
    pub fn with_transparent(mut self, transparent: bool) -> Self {
        self.native_options.viewport = self.native_options.viewport.with_transparent(transparent);
        self
    }

    /// Set the minimum window size.
    pub fn with_min_size(mut self, width: f32, height: f32) -> Self {
        self.native_options.viewport = self
            .native_options
            .viewport
            .with_min_inner_size([width, height]);
        self
    }

    /// Set the window icon from RGBA pixel data.
    pub fn with_icon(mut self, rgba: Vec<u8>, width: u32, height: u32) -> Self {
        let icon = std::sync::Arc::new(egui::IconData {
            rgba,
            width,
            height,
        });
        self.native_options.viewport = self.native_options.viewport.with_icon(icon);
        self
    }

    /// Build the NativeOptions for use with eframe::run_native.
    pub fn build(self) -> eframe::NativeOptions {
        self.native_options
    }
}

impl Default for EguiBackend {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod text_style_tests {
    use super::*;

    /// The text shapes one `text` call paints, and the width it measures.
    fn paint(style: &TextStyle) -> (Vec<egui::epaint::TextShape>, f32) {
        let ctx = egui::Context::default();
        let mut width = 0.0;
        let output = ctx.run(Default::default(), |ctx| {
            let mut painter = EguiPainter::new(ctx);
            painter.text(Position::new(10.0, 10.0), "Weight", style);
            width = painter.measure_text("Weight", style).width;
        });
        let shapes = output
            .shapes
            .into_iter()
            .filter_map(|clipped| match clipped.shape {
                egui::Shape::Text(text) => Some(text),
                _ => None,
            })
            .collect();
        (shapes, width)
    }

    #[test]
    fn bold_is_struck_twice_and_italic_is_slanted() {
        let plain = TextStyle::default();
        let (shapes, width) = paint(&plain);
        assert_eq!(shapes.len(), 1);
        assert!(!shapes[0].galley.job.sections[0].format.italics);

        let marked = TextStyle {
            weight: FontWeight::Bold,
            italic: true,
            ..TextStyle::default()
        };
        let (shapes, bold_width) = paint(&marked);
        assert_eq!(shapes.len(), 2);
        assert!((shapes[0].pos.x - shapes[1].pos.x - BOLD_OFFSET).abs() < 1e-3);
        assert!(shapes[0].galley.job.sections[0].format.italics);
        assert!(bold_width > width);
    }

    #[test]
    fn a_registered_face_is_used_and_a_missing_one_imitated() {
        // A bold family registered (here the regular face under that name,
        // which is all the choice can see); no italic one.
        let ctx = egui::Context::default();
        let mut fonts = egui::FontDefinitions::default();
        let regular = fonts.families[&egui::FontFamily::Proportional].clone();
        fonts
            .families
            .insert(egui::FontFamily::Name(BOLD_FAMILY.into()), regular);
        ctx.set_fonts(fonts);
        let _ = ctx.run(Default::default(), |ctx| {
            let painter = EguiPainter::new(ctx);
            let bold = TextStyle {
                weight: FontWeight::Bold,
                ..TextStyle::default()
            };
            assert_eq!(
                painter.face(&bold),
                (egui::FontFamily::Name(BOLD_FAMILY.into()), false, false)
            );
            let italic = TextStyle {
                italic: true,
                ..TextStyle::default()
            };
            assert_eq!(
                painter.face(&italic),
                (egui::FontFamily::Proportional, true, false)
            );
            let both = TextStyle {
                weight: FontWeight::Bold,
                italic: true,
                ..TextStyle::default()
            };
            assert_eq!(
                painter.face(&both),
                (egui::FontFamily::Name(BOLD_FAMILY.into()), true, false)
            );
        });
    }
}
