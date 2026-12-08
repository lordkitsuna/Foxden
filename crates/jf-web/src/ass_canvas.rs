//! `AssCanvas`: measures and draws laid-out ASS events on a Canvas 2D
//! context, the browser shaping the text. ASS font sizes are line
//! heights (ascent plus descent), so each font's CSS size per ASS size
//! is measured once. Shadows and outlines are drawn opaque on a scratch
//! canvas and copied with their colour's opacity (and blur), so that
//! overlapping strokes never darken; the outline's inside is cut out
//! where the text goes, as libass does (ADR 0036).

use std::collections::HashMap;

use web_sys::CanvasRenderingContext2d;
use web_sys::HtmlCanvasElement;
use web_sys::js_sys::Reflect;
use web_sys::wasm_bindgen::JsValue;

use crate::ass_color::AssColor;
use crate::ass_layout::EventLayout;
use crate::ass_layout::Line;
use crate::ass_layout::Piece;
use crate::ass_layout::Scale;
use crate::ass_layout::TextMeasure;
use crate::ass_tags::ColorSlot;
use crate::ass_text::RunStyle;
use crate::ass_text::StyledEvent;
use crate::ass_text::TextItem;

/// The size fonts are measured at.
const MEASURE_SIZE: f64 = 100.0;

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
    pub origin: (f64, f64),
    fonts: HashMap<String, FontMetrics>,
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
    ) -> Self {
        Self {
            context,
            scratch,
            scratch_context,
            pixel_ratio: 1.0,
            origin: (0.0, 0.0),
            fonts: HashMap::new(),
        }
    }

    /// Draws `event` laid out as `layout` at `time`.
    pub fn draw(&mut self, event: &StyledEvent, layout: &EventLayout, scale: &Scale, time: f64) {
        let fade = event.fade_at(time);
        if event.border_style == 3 {
            for line in &layout.lines {
                self.draw_boxes(event, line, scale, fade);
            }
            for line in &layout.lines {
                for piece in &line.pieces {
                    self.draw_fill(event, line, piece, scale, fade, false);
                }
            }
            return;
        }
        for line in &layout.lines {
            for piece in &line.pieces {
                self.draw_shadow(event, line, piece, scale, fade);
            }
        }
        for line in &layout.lines {
            for piece in &line.pieces {
                self.draw_outline(event, line, piece, scale, fade);
            }
        }
        for line in &layout.lines {
            for piece in &line.pieces {
                self.draw_fill(event, line, piece, scale, fade, true);
            }
        }
    }

    fn metrics(&mut self, style: &RunStyle) -> FontMetrics {
        let key = format!("{}|{}|{}", style.font_name, style.weight, style.italic);
        if let Some(metrics) = self.fonts.get(&key) {
            return *metrics;
        }
        self.context.set_font(&css_font(style, MEASURE_SIZE));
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

    /// Sets `context`'s font and spacing for `style` at `scale`.
    fn set_font(&mut self, context_is_scratch: bool, style: &RunStyle, scale: &Scale) {
        let metrics = self.metrics(style);
        let size = style.font_size * scale.y * metrics.css_per_size;
        let context = if context_is_scratch {
            &self.scratch_context
        } else {
            &self.context
        };
        context.set_font(&css_font(style, size));
        // `letterSpacing` is not in web-sys yet.
        drop(Reflect::set(
            context,
            &JsValue::from_str("letterSpacing"),
            &JsValue::from_str(&format!("{}px", style.spacing * scale.y)),
        ));
    }

    /// Places `context` at the piece's baseline, scaled by `\fscx`/`\fscy`.
    fn place(
        &self,
        context: &CanvasRenderingContext2d,
        line: &Line,
        piece: &Piece,
        style: &RunStyle,
        offset: (f64, f64),
    ) {
        let ratio = self.pixel_ratio;
        drop(context.set_transform(
            ratio,
            0.0,
            0.0,
            ratio,
            (self.origin.0 + piece.x + offset.0) * ratio,
            (self.origin.1 + line.baseline + offset.1) * ratio,
        ));
        drop(context.scale(style.scale_x / 100.0, style.scale_y / 100.0));
    }

    fn draw_fill(
        &mut self,
        event: &StyledEvent,
        line: &Line,
        piece: &Piece,
        scale: &Scale,
        fade: f64,
        has_border: bool,
    ) {
        let Some(style) = run_style(event, piece) else {
            return;
        };
        let color = style.color(ColorSlot::Primary);
        let opacity = color.opacity(fade);
        if opacity <= 0.0 {
            return;
        }
        self.set_font(false, style, scale);
        let context = &self.context;
        context.save();
        self.place(context, line, piece, style, (0.0, 0.0));
        context.set_global_alpha(opacity);
        context.set_fill_style_str(&color.to_css());
        let border = has_border && border_width(style, scale) > 0.0;
        let blur = if border {
            0.0
        } else {
            blur_radius(style, scale)
        };
        if blur > 0.0 {
            context.set_filter(&format!("blur({}px)", blur * self.pixel_ratio));
        }
        drop(context.fill_text(&piece.text, 0.0, 0.0));
        decorations(context, style, scale, piece, Stroke::None);
        context.restore();
    }

    fn draw_outline(
        &mut self,
        event: &StyledEvent,
        line: &Line,
        piece: &Piece,
        scale: &Scale,
        fade: f64,
    ) {
        let Some(style) = run_style(event, piece) else {
            return;
        };
        let border = border_width(style, scale);
        let color = style.color(ColorSlot::Outline);
        let opacity = color.opacity(fade);
        if border <= 0.0 || opacity <= 0.0 {
            return;
        }
        let blur = blur_radius(style, scale);
        let rect = self.piece_rect(line, piece, border + blur * 3.0);
        self.clear_scratch(rect);
        self.set_font(true, style, scale);
        let context = &self.scratch_context;
        context.save();
        self.place(context, line, piece, style, (0.0, 0.0));
        stroke_text(context, piece, style, scale, border, color);
        // The text's inside stays clear (libass cuts it out).
        drop(context.set_global_composite_operation("destination-out"));
        context.set_fill_style_str("#000");
        drop(context.fill_text(&piece.text, 0.0, 0.0));
        context.restore();
        self.copy_scratch(rect, opacity, blur);
    }

    fn draw_shadow(
        &mut self,
        event: &StyledEvent,
        line: &Line,
        piece: &Piece,
        scale: &Scale,
        fade: f64,
    ) {
        let Some(style) = run_style(event, piece) else {
            return;
        };
        let offset = (style.shadow_x * scale.border, style.shadow_y * scale.border);
        let color = style.color(ColorSlot::Back);
        let opacity = color.opacity(fade);
        if (offset.0 == 0.0 && offset.1 == 0.0) || opacity <= 0.0 {
            return;
        }
        let border = border_width(style, scale);
        let blur = blur_radius(style, scale);
        let pad = border + blur * 3.0 + offset.0.abs().max(offset.1.abs());
        let rect = self.piece_rect(line, piece, pad);
        self.clear_scratch(rect);
        self.set_font(true, style, scale);
        let context = &self.scratch_context;
        context.save();
        self.place(context, line, piece, style, offset);
        context.set_fill_style_str(&color.to_css());
        drop(context.fill_text(&piece.text, 0.0, 0.0));
        decorations(context, style, scale, piece, Stroke::None);
        if border > 0.0 {
            stroke_text(context, piece, style, scale, border, color);
        }
        context.restore();
        self.copy_scratch(rect, opacity, blur);
    }

    /// BorderStyle 3: a box behind each line in the outline colour, its
    /// shadow in the back colour.
    fn draw_boxes(&self, event: &StyledEvent, line: &Line, scale: &Scale, fade: f64) {
        let Some(style) = line
            .pieces
            .first()
            .and_then(|piece| run_style(event, piece))
        else {
            return;
        };
        let border = border_width(style, scale);
        let shadow = (style.shadow_x * scale.border, style.shadow_y * scale.border);
        let context = &self.context;
        let ratio = self.pixel_ratio;
        let draw = |color: AssColor, offset: (f64, f64)| {
            let opacity = color.opacity(fade);
            if opacity <= 0.0 {
                return;
            }
            context.save();
            drop(context.set_transform(ratio, 0.0, 0.0, ratio, 0.0, 0.0));
            context.set_global_alpha(opacity);
            context.set_fill_style_str(&color.to_css());
            context.fill_rect(
                self.origin.0 + line.left - border + offset.0,
                self.origin.1 + line.top - border + offset.1,
                line.width + 2.0 * border,
                line.height + 2.0 * border,
            );
            context.restore();
        };
        if shadow != (0.0, 0.0) {
            draw(style.color(ColorSlot::Back), shadow);
        }
        draw(style.color(ColorSlot::Outline), (0.0, 0.0));
    }

    /// The piece's area with `pad` around it, in device pixels, within
    /// the canvas.
    fn piece_rect(&self, line: &Line, piece: &Piece, pad: f64) -> DeviceRect {
        let ratio = self.pixel_ratio;
        // Italics and spacing reach past the measured width.
        let slant = line.height * 0.3;
        let left = (self.origin.0 + piece.x - pad - slant) * ratio;
        let top = (self.origin.1 + line.top - pad) * ratio;
        let width = (piece.width + 2.0 * (pad + slant)) * ratio;
        let height = (line.height + 2.0 * pad) * ratio;
        let canvas_width = f64::from(self.scratch.width());
        let canvas_height = f64::from(self.scratch.height());
        let x = left.clamp(0.0, canvas_width).floor();
        let y = top.clamp(0.0, canvas_height).floor();
        DeviceRect {
            x,
            y,
            width: ((left + width).clamp(0.0, canvas_width) - x).ceil(),
            height: ((top + height).clamp(0.0, canvas_height) - y).ceil(),
        }
    }

    fn clear_scratch(&self, rect: DeviceRect) {
        let context = &self.scratch_context;
        drop(context.set_transform(1.0, 0.0, 0.0, 1.0, 0.0, 0.0));
        context.clear_rect(rect.x, rect.y, rect.width, rect.height);
    }

    /// Copies `rect` of the scratch canvas onto the overlay.
    fn copy_scratch(&self, rect: DeviceRect, opacity: f64, blur: f64) {
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return;
        }
        let context = &self.context;
        context.save();
        drop(context.set_transform(1.0, 0.0, 0.0, 1.0, 0.0, 0.0));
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
        self.set_font(false, style, scale);
        self.context
            .measure_text(text)
            .map_or(0.0, |metrics| metrics.width())
    }

    fn ascent_ratio(&mut self, style: &RunStyle) -> f64 {
        self.metrics(style).ascent_ratio
    }
}

/// Whether decorations are stroked too.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Stroke {
    None,
    Width(f64),
}

fn stroke_text(
    context: &CanvasRenderingContext2d,
    piece: &Piece,
    style: &RunStyle,
    scale: &Scale,
    border: f64,
    color: AssColor,
) {
    context.set_stroke_style_str(&color.to_css());
    // The width is drawn in the piece's scaled space: undo `\fscx` on it.
    let squeeze = (style.scale_x.min(style.scale_y) / 100.0).max(0.01);
    context.set_line_width(2.0 * border / squeeze);
    context.set_line_join("round");
    context.set_fill_style_str(&color.to_css());
    drop(context.stroke_text(&piece.text, 0.0, 0.0));
    drop(context.fill_text(&piece.text, 0.0, 0.0));
    decorations(
        context,
        style,
        scale,
        piece,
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

/// The CSS font for `style` at `size` CSS pixels, the browser's sans
/// serif behind it.
fn css_font(style: &RunStyle, size: f64) -> String {
    let slant = if style.italic { "italic" } else { "normal" };
    let family = style.font_name.replace(['"', '\\'], "");
    format!(
        "{slant} {} {size:.3}px \"{family}\", sans-serif",
        style.weight
    )
}
