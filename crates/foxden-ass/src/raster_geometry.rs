//! Geometry the raster backend draws with (ADR 0058): run transforms,
//! outline strokes, decoration bars, border and blur sizes, as foxden-web's
//! canvas computes them.

use tiny_skia::LineCap;
use tiny_skia::LineJoin;
use tiny_skia::Path;
use tiny_skia::PathBuilder;
use tiny_skia::Rect;
use tiny_skia::Stroke;
use tiny_skia::Transform;

use crate::ass_layout::Scale;
use crate::ass_tags::Point;
use crate::ass_text::RunStyle;
use crate::ass_transform::Affine;

/// Frame pixels, moved by `offset` and turned as `style` asks.
pub fn turned(style: &RunStyle, origin: Point, offset: Point) -> Affine {
    Affine::translation(offset.x, offset.y).then(Affine::rotation_about(style.rotation, origin))
}

#[expect(clippy::cast_possible_truncation, reason = "tiny-skia works in f32")]
pub fn transform(matrix: Affine) -> Transform {
    Transform::from_row(
        matrix.a as f32,
        matrix.b as f32,
        matrix.c as f32,
        matrix.d as f32,
        matrix.e as f32,
        matrix.f as f32,
    )
}

/// `path` stroked `border` pixels out (round, as the canvas strokes),
/// in the piece's scaled space.
pub fn stroked(path: &Path, style: &RunStyle, border: f64) -> Option<Path> {
    // The width is drawn in the piece's scaled space: undo `\fscx` on it.
    let squeeze = (style.scale_x.min(style.scale_y) / 100.0).max(0.01);
    #[expect(clippy::cast_possible_truncation, reason = "stroke widths in f32")]
    let width = (2.0 * border / squeeze) as f32;
    let stroke = Stroke {
        width,
        line_join: LineJoin::Round,
        line_cap: LineCap::Round,
        ..Stroke::default()
    };
    path.stroke(&stroke, 1.0)
}

/// Underline and strike-out bars.
pub fn decorations(builder: &mut PathBuilder, style: &RunStyle, scale: &Scale, width: f32) {
    let height = style.font_size * scale.y;
    let thickness = (height / 16.0).max(1.0);
    let mut bars = Vec::new();
    if style.underline {
        bars.push(height * 0.1);
    }
    if style.strike_out {
        bars.push(-height * 0.28);
    }
    for top in bars {
        #[expect(clippy::cast_possible_truncation, reason = "pixel sizes in f32")]
        let (top, thickness) = (top as f32, thickness as f32);
        if let Some(rect) = Rect::from_xywh(0.0, top, width, thickness) {
            builder.push_rect(rect);
        }
    }
}

/// The outline's width in pixels (strokes are round: the larger of
/// `\xbord` and `\ybord`).
pub fn border_width(style: &RunStyle, scale: &Scale) -> f64 {
    style.border_x.max(style.border_y) * scale.border
}

/// `\blur`, and `\be` as an approximate Gaussian, in pixels.
pub fn blur_radius(style: &RunStyle, scale: &Scale) -> f64 {
    let edge = if style.edge_blur > 0.0 {
        style.edge_blur.sqrt() * 0.6
    } else {
        0.0
    };
    (style.blur + edge) * scale.border
}
