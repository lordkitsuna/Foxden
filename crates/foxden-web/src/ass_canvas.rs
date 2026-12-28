//! `AssCanvas`: measures and draws laid-out ASS events on a Canvas 2D
//! context, the browser shaping the text. ASS font sizes are line
//! heights (ascent plus descent), so each font's CSS size per ASS size
//! comes from its file's extent when the video carries it, and is
//! measured once otherwise. Shadows and outlines are drawn opaque on a
//! scratch canvas and copied with their colour's opacity (and blur), so that
//! overlapping strokes never darken; the outline's inside is cut out
//! where the text goes, as libass does. Runs are rotated and sheared
//! about the event's origin, sweeping karaoke fills part of a run, and
//! `\clip`/`\iclip` rectangles clip the whole event (ADR 0036). Each
//! style's font is followed by the server's fallback fonts, when it sends
//! them, then the browser's sans serif.

use std::collections::HashMap;

use web_sys::CanvasRenderingContext2d;
use web_sys::CanvasWindingRule;
use web_sys::HtmlCanvasElement;
use web_sys::js_sys::Reflect;
use web_sys::wasm_bindgen::JsValue;

use foxden_ass::Affine;
use foxden_ass::AssColor;
use foxden_ass::ColorSlot;
use foxden_ass::EventLayout;
use foxden_ass::FontNames;
use foxden_ass::Line;
use foxden_ass::Piece;
use foxden_ass::Point;
use foxden_ass::RunStyle;
use foxden_ass::Scale;
use foxden_ass::StyledEvent;
use foxden_ass::TextItem;
use foxden_ass::TextMeasure;
use foxden_ass::ass_fonts;

/// The size fonts are measured at.
const MEASURE_SIZE: f64 = 100.0;

/// Far enough to reach past any text (clip rectangles' outsides).
const FAR: f64 = 100_000.0;

/// No offset.
const NOWHERE: Point = Point { x: 0.0, y: 0.0 };

/// A font's measurements.
#[derive(Debug, Clone, Copy)]
struct FontMetrics {
    /// CSS pixels per pixel of ASS font size.
    css_per_size: f64,
    /// The share of the height above the baseline.
    ascent_ratio: f64,
}

/// The overlay's two canvases and how they map to the picture.
pub struct AssCanvas {
    pub context: CanvasRenderingContext2d,
    pub scratch: HtmlCanvasElement,
    pub scratch_context: CanvasRenderingContext2d,
    /// Device pixels per CSS pixel.
    pub pixel_ratio: f64,
    /// The picture's top-left corner in the canvas (CSS pixels).
    pub picture_origin: Point,
    fonts: HashMap<String, FontMetrics>,
    /// The fonts the video carries (and the fallback fonts), as read
    /// from their files.
    carried: Vec<FontNames>,
    /// The fallback fonts' families as a CSS font list's tail
    /// (`"A", "B", `), put between each style's font and `sans-serif`.
    fallback_stack: String,
    /// Texts measured, by font and spacing: an animated event is laid
    /// out again on every frame, and `measureText` is a call into the
    /// browser each time.
    widths: HashMap<MeasuredText, f64>,
}

/// A text as measured: its CSS font, letter spacing and characters.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct MeasuredText {
    font: String,
    spacing_bits: u64,
    text: String,
}

/// The most widths kept; past it they are forgotten all at once.
const MAX_WIDTHS: usize = 4096;

/// What every run of an event is drawn with.
#[derive(Debug, Clone, Copy)]
struct EventFrame {
    /// The fade's transparency (0 to 255).
    fade: f64,
    /// What runs rotate about (picture pixels).
    origin: Point,
}

/// A run's piece with its line and style.
#[derive(Clone, Copy)]
struct Placed<'a> {
    line: &'a Line,
    piece: &'a Piece,
    style: &'a RunStyle,
}

/// A rectangle in device pixels.
#[derive(Debug, Clone, Copy)]
struct DeviceRect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

impl AssCanvas {
    pub fn new(
        context: CanvasRenderingContext2d,
        scratch: HtmlCanvasElement,
        scratch_context: CanvasRenderingContext2d,
        carried: Vec<FontNames>,
        fallback_families: &[String],
    ) -> Self {
        Self {
            context,
            scratch,
            scratch_context,
            pixel_ratio: 1.0,
            picture_origin: NOWHERE,
            fonts: HashMap::new(),
            carried,
            fallback_stack: fallback_stack(fallback_families),
            widths: HashMap::new(),
        }
    }

    /// Draws `event` (resolved for `time`) laid out as `layout`.
    pub fn draw(&mut self, event: &StyledEvent, layout: &EventLayout, scale: &Scale, time: f64) {
        let frame = EventFrame {
            fade: event.fade_at(time),
            origin: event.origin.map_or(layout.anchor, |origin| Point {
                x: origin.x * scale.x,
                y: origin.y * scale.y,
            }),
        };
        let clipped = self.clip(event, scale);
        let pieces = placed(event, layout);
        if event.border_style == 3 {
            for line in &layout.lines {
                self.draw_boxes(event, line, scale, frame);
            }
            for placed in &pieces {
                self.draw_fill(*placed, scale, frame, false);
            }
        } else {
            for placed in &pieces {
                self.draw_shadow(*placed, scale, frame);
            }
            for placed in &pieces {
                self.draw_outline(*placed, scale, frame);
            }
            for placed in &pieces {
                self.draw_fill(*placed, scale, frame, true);
            }
        }
        if clipped {
            self.context.restore();
        }
    }

    /// Clips the overlay to the event's rectangle (or its outside) until
    /// the caller restores it; whether it did.
    fn clip(&self, event: &StyledEvent, scale: &Scale) -> bool {
        let Some(clip) = event.clip else {
            return false;
        };
        let context = &self.context;
        context.save();
        set_matrix(context, self.device());
        context.begin_path();
        if clip.inverse {
            context.rect(-FAR, -FAR, 2.0 * FAR, 2.0 * FAR);
        }
        let rect = clip.rect;
        context.rect(
            rect.left * scale.x,
            rect.top * scale.y,
            (rect.right - rect.left) * scale.x,
            (rect.bottom - rect.top) * scale.y,
        );
        context.clip_with_canvas_winding_rule(CanvasWindingRule::Evenodd);
        true
    }

    /// Picture pixels to device pixels.
    fn device(&self) -> Affine {
        Affine::scaling(self.pixel_ratio, self.pixel_ratio).then(Affine::translation(
            self.picture_origin.x,
            self.picture_origin.y,
        ))
    }

    /// Picture pixels, moved by `offset` and turned as `style` asks, to
    /// device pixels.
    fn turned(&self, style: &RunStyle, frame: EventFrame, offset: Point) -> Affine {
        self.device()
            .then(Affine::translation(offset.x, offset.y))
            .then(Affine::rotation_about(style.rotation, frame.origin))
    }

    fn metrics(&mut self, style: &RunStyle) -> FontMetrics {
        let key = format!("{}|{}|{}", style.font_name, style.weight, style.italic);
        if let Some(metrics) = self.fonts.get(&key) {
            return *metrics;
        }
        // The canvas measures hhea's height, where libass uses the OS/2
        // Windows one: a carried font's file says which.
        let carried =
            ass_fonts::extent_for(&self.carried, &style.font_name, style.weight, style.italic)
                .and_then(|extent| {
                    Some(FontMetrics {
                        css_per_size: extent.ems_per_size()?,
                        ascent_ratio: extent.ascent_ratio(),
                    })
                });
        if let Some(metrics) = carried {
            self.fonts.insert(key, metrics);
            return metrics;
        }
        self.context
            .set_font(&css_font(style, MEASURE_SIZE, &self.fallback_stack));
        let measured = self.context.measure_text("H").ok();
        let (ascent, descent) = measured.map_or((0.0, 0.0), |text| {
            (
                text.font_bounding_box_ascent(),
                text.font_bounding_box_descent(),
            )
        });
        let metrics = if ascent + descent > 0.0 {
            FontMetrics {
                css_per_size: MEASURE_SIZE / (ascent + descent),
                ascent_ratio: ascent / (ascent + descent),
            }
        } else {
            FontMetrics {
                css_per_size: 1.0,
                ascent_ratio: 0.8,
            }
        };
        self.fonts.insert(key, metrics);
        metrics
    }

    /// Sets the overlay's or the scratch canvas's font and spacing.
    fn set_font(&mut self, on_scratch: bool, style: &RunStyle, scale: &Scale) {
        let metrics = self.metrics(style);
        let size = style.font_size * scale.y * metrics.css_per_size;
        let context = if on_scratch {
            &self.scratch_context
        } else {
            &self.context
        };
        context.set_font(&css_font(style, size, &self.fallback_stack));
        // `letterSpacing` is not in web-sys yet.
        drop(Reflect::set(
            context,
            &JsValue::from_str("letterSpacing"),
            &JsValue::from_str(&format!("{}px", style.spacing * scale.y)),
        ));
    }

    /// Places `context` at the piece's baseline, turned, then scaled by
    /// `\fscx`/`\fscy`.
    fn place(
        &self,
        context: &CanvasRenderingContext2d,
        placed: Placed<'_>,
        frame: EventFrame,
        offset: Point,
    ) {
        let matrix = self
            .turned(placed.style, frame, offset)
            .then(Affine::translation(placed.piece.x, placed.line.baseline))
            .then(Affine::scaling(
                placed.style.scale_x / 100.0,
                placed.style.scale_y / 100.0,
            ));
        set_matrix(context, matrix);
    }

    fn draw_fill(
        &mut self,
        placed: Placed<'_>,
        scale: &Scale,
        frame: EventFrame,
        has_border: bool,
    ) {
        let style = placed.style;
        self.set_font(false, style, scale);
        let context = &self.context;
        context.save();
        self.place(context, placed, frame, NOWHERE);
        let border = has_border && border_width(style, scale) > 0.0;
        let blur = if border {
            0.0
        } else {
            blur_radius(style, scale)
        };
        if blur > 0.0 {
            context.set_filter(&format!("blur({}px)", blur * self.pixel_ratio));
        }
        let local_width = placed.piece.width / (style.scale_x / 100.0).max(0.01);
        let split = style
            .sweep
            .map_or(local_width + FAR, |sweep| local_width * sweep);
        // Sung (or plain) text left of the split, the rest still to come.
        for (color, from, to) in [
            (style.color(ColorSlot::Primary), -FAR, split),
            (style.color(ColorSlot::Secondary), split, local_width + FAR),
        ] {
            let opacity = color.opacity(frame.fade);
            if opacity <= 0.0 || to <= from {
                continue;
            }
            context.save();
            context.begin_path();
            context.rect(from, -FAR, to - from, 2.0 * FAR);
            context.clip();
            context.set_global_alpha(opacity);
            context.set_fill_style_str(&color.to_css());
            drop(context.fill_text(&placed.piece.text, 0.0, 0.0));
            decorations(context, style, scale, placed.piece, Stroke::None);
            context.restore();
        }
        context.restore();
    }

    fn draw_outline(&mut self, placed: Placed<'_>, scale: &Scale, frame: EventFrame) {
        let style = placed.style;
        let border = border_width(style, scale);
        let color = style.color(ColorSlot::Outline);
        let opacity = color.opacity(frame.fade);
        if border <= 0.0 || opacity <= 0.0 {
            return;
        }
        let blur = blur_radius(style, scale);
        let rect = self.piece_rect(placed, border + blur * 3.0, frame, NOWHERE);
        self.clear_scratch(rect);
        self.set_font(true, style, scale);
        let context = &self.scratch_context;
        context.save();
        self.place(context, placed, frame, NOWHERE);
        stroke_text(context, placed, scale, border, color);
        // The text's inside stays clear (libass cuts it out).
        drop(context.set_global_composite_operation("destination-out"));
        context.set_fill_style_str("#000");
        drop(context.fill_text(&placed.piece.text, 0.0, 0.0));
        context.restore();
        self.copy_scratch(rect, opacity, blur);
    }

    fn draw_shadow(&mut self, placed: Placed<'_>, scale: &Scale, frame: EventFrame) {
        let style = placed.style;
        let offset = Point {
            x: style.shadow_x * scale.border,
            y: style.shadow_y * scale.border,
        };
        let color = style.color(ColorSlot::Back);
        let opacity = color.opacity(frame.fade);
        if (offset.x == 0.0 && offset.y == 0.0) || opacity <= 0.0 {
            return;
        }
        let border = border_width(style, scale);
        let blur = blur_radius(style, scale);
        let rect = self.piece_rect(placed, border + blur * 3.0, frame, offset);
        self.clear_scratch(rect);
        self.set_font(true, style, scale);
        let context = &self.scratch_context;
        context.save();
        self.place(context, placed, frame, offset);
        context.set_fill_style_str(&color.to_css());
        drop(context.fill_text(&placed.piece.text, 0.0, 0.0));
        decorations(context, style, scale, placed.piece, Stroke::None);
        if border > 0.0 {
            stroke_text(context, placed, scale, border, color);
        }
        context.restore();
        self.copy_scratch(rect, opacity, blur);
    }

    /// BorderStyle 3: a box behind each line in the outline colour, its
    /// shadow in the back colour, turned as the line's first run.
    fn draw_boxes(&self, event: &StyledEvent, line: &Line, scale: &Scale, frame: EventFrame) {
        let Some(style) = line
            .pieces
            .first()
            .and_then(|piece| run_style(event, piece))
        else {
            return;
        };
        let border = border_width(style, scale);
        let shadow = Point {
            x: style.shadow_x * scale.border,
            y: style.shadow_y * scale.border,
        };
        let context = &self.context;
        let draw = |color: AssColor, offset: Point| {
            let opacity = color.opacity(frame.fade);
            if opacity <= 0.0 {
                return;
            }
            context.save();
            set_matrix(context, self.turned(style, frame, offset));
            context.set_global_alpha(opacity);
            context.set_fill_style_str(&color.to_css());
            context.fill_rect(
                line.left - border,
                line.top - border,
                line.width + 2.0 * border,
                line.height + 2.0 * border,
            );
            context.restore();
        };
        if shadow.x != 0.0 || shadow.y != 0.0 {
            draw(style.color(ColorSlot::Back), shadow);
        }
        draw(style.color(ColorSlot::Outline), NOWHERE);
    }

    /// The piece's area with `pad` around it, moved by `offset` and
    /// turned, in device pixels within the canvas.
    fn piece_rect(
        &self,
        placed: Placed<'_>,
        pad: f64,
        frame: EventFrame,
        offset: Point,
    ) -> DeviceRect {
        let (line, piece) = (placed.line, placed.piece);
        // Italics and spacing reach past the measured width.
        let slant = line.height * 0.3;
        let (left, right) = (piece.x - pad - slant, piece.x + piece.width + pad + slant);
        let (top, bottom) = (line.top - pad, line.top + line.height + pad);
        let matrix = self.turned(placed.style, frame, offset);
        let mut low = Point {
            x: f64::INFINITY,
            y: f64::INFINITY,
        };
        let mut high = Point {
            x: f64::NEG_INFINITY,
            y: f64::NEG_INFINITY,
        };
        for (x, y) in [(left, top), (right, top), (left, bottom), (right, bottom)] {
            let corner = matrix.apply(Point { x, y });
            low = Point {
                x: low.x.min(corner.x),
                y: low.y.min(corner.y),
            };
            high = Point {
                x: high.x.max(corner.x),
                y: high.y.max(corner.y),
            };
        }
        let width = f64::from(self.scratch.width());
        let height = f64::from(self.scratch.height());
        let x = low.x.clamp(0.0, width).floor();
        let y = low.y.clamp(0.0, height).floor();
        DeviceRect {
            x,
            y,
            width: (high.x.clamp(0.0, width) - x).ceil(),
            height: (high.y.clamp(0.0, height) - y).ceil(),
        }
    }

    fn clear_scratch(&self, rect: DeviceRect) {
        let context = &self.scratch_context;
        set_matrix(context, Affine::IDENTITY);
        context.clear_rect(rect.x, rect.y, rect.width, rect.height);
    }

    /// Copies `rect` of the scratch canvas onto the overlay.
    fn copy_scratch(&self, rect: DeviceRect, opacity: f64, blur: f64) {
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return;
        }
        let context = &self.context;
        context.save();
        set_matrix(context, Affine::IDENTITY);
        context.set_global_alpha(opacity);
        if blur > 0.0 {
            context.set_filter(&format!("blur({}px)", blur * self.pixel_ratio));
        }
        drop(
            context.draw_image_with_html_canvas_element_and_sw_and_sh_and_dx_and_dy_and_dw_and_dh(
                &self.scratch,
                rect.x,
                rect.y,
                rect.width,
                rect.height,
                rect.x,
                rect.y,
                rect.width,
                rect.height,
            ),
        );
        context.restore();
    }
}

impl TextMeasure for AssCanvas {
    fn width(&mut self, style: &RunStyle, scale: &Scale, text: &str) -> f64 {
        let metrics = self.metrics(style);
        let key = MeasuredText {
            font: css_font(
                style,
                style.font_size * scale.y * metrics.css_per_size,
                &self.fallback_stack,
            ),
            spacing_bits: (style.spacing * scale.y).to_bits(),
            text: text.to_owned(),
        };
        if let Some(width) = self.widths.get(&key) {
            return *width;
        }
        self.set_font(false, style, scale);
        let width = self
            .context
            .measure_text(text)
            .map_or(0.0, |metrics| metrics.width());
        if self.widths.len() >= MAX_WIDTHS {
            self.widths.clear();
        }
        self.widths.insert(key, width);
        width
    }

    fn ascent_ratio(&mut self, style: &RunStyle) -> f64 {
        self.metrics(style).ascent_ratio
    }
}

fn set_matrix(context: &CanvasRenderingContext2d, matrix: Affine) {
    drop(context.set_transform(matrix.a, matrix.b, matrix.c, matrix.d, matrix.e, matrix.f));
}

/// The layout's pieces with their runs' styles.
fn placed<'a>(event: &'a StyledEvent, layout: &'a EventLayout) -> Vec<Placed<'a>> {
    let mut placed = Vec::new();
    for line in &layout.lines {
        for piece in &line.pieces {
            if let Some(style) = run_style(event, piece) {
                placed.push(Placed { line, piece, style });
            }
        }
    }
    placed
}

/// Whether decorations are stroked too.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Stroke {
    None,
    Width(f64),
}

fn stroke_text(
    context: &CanvasRenderingContext2d,
    placed: Placed<'_>,
    scale: &Scale,
    border: f64,
    color: AssColor,
) {
    let style = placed.style;
    context.set_stroke_style_str(&color.to_css());
    // The width is drawn in the piece's scaled space: undo `\fscx` on it.
    let squeeze = (style.scale_x.min(style.scale_y) / 100.0).max(0.01);
    context.set_line_width(2.0 * border / squeeze);
    context.set_line_join("round");
    context.set_fill_style_str(&color.to_css());
    drop(context.stroke_text(&placed.piece.text, 0.0, 0.0));
    drop(context.fill_text(&placed.piece.text, 0.0, 0.0));
    decorations(
        context,
        style,
        scale,
        placed.piece,
        Stroke::Width(2.0 * border / squeeze),
    );
}

/// Underline and strike-out bars (filled; stroked too for outlines).
fn decorations(
    context: &CanvasRenderingContext2d,
    style: &RunStyle,
    scale: &Scale,
    piece: &Piece,
    stroke: Stroke,
) {
    if !style.underline && !style.strike_out {
        return;
    }
    let height = style.font_size * scale.y;
    let thickness = (height / 16.0).max(1.0);
    let width = piece.width / (style.scale_x / 100.0).max(0.01);
    let mut bars = Vec::new();
    if style.underline {
        bars.push(height * 0.1);
    }
    if style.strike_out {
        bars.push(-height * 0.28);
    }
    for top in bars {
        context.fill_rect(0.0, top, width, thickness);
        if let Stroke::Width(line_width) = stroke {
            context.set_line_width(line_width);
            context.stroke_rect(0.0, top, width, thickness);
        }
    }
}

fn run_style<'a>(event: &'a StyledEvent, piece: &Piece) -> Option<&'a RunStyle> {
    match event.items.get(piece.item)? {
        TextItem::Run(run) => Some(&run.style),
        TextItem::Break => None,
    }
}

/// The outline's width in CSS pixels (canvas strokes are round: the
/// larger of `\xbord` and `\ybord`).
fn border_width(style: &RunStyle, scale: &Scale) -> f64 {
    style.border_x.max(style.border_y) * scale.border
}

/// `\blur`, and `\be` as an approximate Gaussian, in CSS pixels.
fn blur_radius(style: &RunStyle, scale: &Scale) -> f64 {
    let edge = if style.edge_blur > 0.0 {
        style.edge_blur.sqrt() * 0.6
    } else {
        0.0
    };
    (style.blur + edge) * scale.border
}

/// The CSS font for `style` at `size` CSS pixels, the fallback fonts
/// (`fallback_stack`) and the browser's sans serif behind it.
fn css_font(style: &RunStyle, size: f64, fallback_stack: &str) -> String {
    let slant = if style.italic { "italic" } else { "normal" };
    let family = quoted_family(&style.font_name);
    format!(
        "{slant} {} {size:.3}px {family}, {fallback_stack}sans-serif",
        style.weight
    )
}

/// `families` as the start of a CSS font list, each followed by `, `.
fn fallback_stack(families: &[String]) -> String {
    let mut stack = String::new();
    for family in families {
        stack.push_str(&quoted_family(family));
        stack.push_str(", ");
    }
    stack
}

/// `family` as a quoted CSS family name, without the quotes and
/// backslashes it may hold.
fn quoted_family(family: &str) -> String {
    format!("\"{}\"", family.replace(['"', '\\'], ""))
}

#[cfg(test)]
mod tests {
    use foxden_ass::AssStyle;

    use super::*;

    #[test]
    fn fallback_fonts_come_between_the_style_font_and_sans_serif() {
        let style = RunStyle::of(&AssStyle {
            font_name: "Main".to_owned(),
            weight: 700,
            italic: true,
            ..AssStyle::default()
        });
        assert_eq!(
            css_font(&style, 20.0, &fallback_stack(&[])),
            "italic 700 20.000px \"Main\", sans-serif",
            "no fallback fonts"
        );
        let stack = fallback_stack(&["Noto Sans JP".to_owned(), "Odd\"Name\\".to_owned()]);
        assert_eq!(
            css_font(&style, 20.0, &stack),
            "italic 700 20.000px \"Main\", \"Noto Sans JP\", \"OddName\", sans-serif"
        );
    }
}
