//! `RasterCanvas`: draws laid-out events into an RGBA frame for burn-in
//! (ADR 0058), as foxden-web's canvas draws them in the browser: shadows,
//! then outlines (their inside cut out, as libass does), then fills, or
//! BorderStyle 3 boxes under the fills; karaoke fills split at the sung
//! share; blur, clips, rotation and `\fscx`/`\fscy` as transforms.

use tiny_skia::Color;
use tiny_skia::Path;
use tiny_skia::PathBuilder;
use tiny_skia::Pixmap;
use tiny_skia::Rect;
use tiny_skia::Transform;

use crate::ass_layout::EventLayout;
use crate::ass_layout::Line;
use crate::ass_layout::Piece;
use crate::ass_layout::Scale;
use crate::ass_layout::TextMeasure;
use crate::ass_tags::ColorSlot;
use crate::ass_tags::Point;
use crate::ass_text::RunStyle;
use crate::ass_text::StyledEvent;
use crate::ass_text::TextItem;
use crate::ass_transform::Affine;
use crate::raster_coverage::PixelClip;
use crate::raster_coverage::RasterCoverage;
use crate::raster_fonts::RasterFonts;
use crate::raster_geometry;

/// Far enough to reach past any text (karaoke split rectangles).
const FAR: f32 = 100_000.0;

/// No offset.
const NOWHERE: Point = Point { x: 0.0, y: 0.0 };

/// The frame events are drawn into, and the fonts they are drawn with.
pub struct RasterCanvas {
    /// Premultiplied RGBA, the frame's size.
    pub frame: Pixmap,
    pub fonts: RasterFonts,
}

/// What every run of an event is drawn with.
#[derive(Debug, Clone, Copy)]
struct EventFrame {
    /// The fade's transparency (0 to 255).
    fade: f64,
    /// What runs rotate about (frame pixels).
    origin: Point,
}

/// A run's piece with its line and style.
#[derive(Clone, Copy)]
struct Placed<'a> {
    line: &'a Line,
    piece: &'a Piece,
    style: &'a RunStyle,
}

/// A placed piece and its shape (`None`: nothing to draw).
struct ShapedPiece<'a> {
    placed: Placed<'a>,
    shape: Option<Shape>,
}

/// Whether the event draws outlines and shadows (BorderStyle 1) or
/// boxes (3): fills are blurred only without an outline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Border {
    Outlined,
    Boxed,
}

/// A piece's glyphs (with underline and strike-out bars) in its own
/// space: the baseline's start at the origin, before `\fscx`/`\fscy`.
struct Shape {
    path: Path,
    /// Its advance in that space.
    width: f32,
}

impl RasterCanvas {
    /// A transparent `width` by `height` frame.
    ///
    /// # Panics
    /// The size is zero or too large for a frame.
    pub fn new(width: u32, height: u32, fonts: RasterFonts) -> Self {
        Self {
            frame: Pixmap::new(width, height).expect("frame sizes are positive video sizes"),
            fonts,
        }
    }

    /// Makes the frame transparent again.
    pub fn clear(&mut self) {
        self.frame.fill(Color::TRANSPARENT);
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
        let clip = event.clip.map(|clip| PixelClip {
            left: clip.rect.left * scale.x,
            top: clip.rect.top * scale.y,
            right: clip.rect.right * scale.x,
            bottom: clip.rect.bottom * scale.y,
            inverse: clip.inverse,
        });
        let mut pieces = Vec::new();
        for line in &layout.lines {
            for piece in &line.pieces {
                if let Some(style) = run_style(event, piece) {
                    let shape = self.shape(style, scale, piece);
                    pieces.push(ShapedPiece {
                        placed: Placed { line, piece, style },
                        shape,
                    });
                }
            }
        }
        let clip = clip.as_ref();
        if event.border_style == 3 {
            for line in &layout.lines {
                self.draw_boxes(event, line, scale, frame, clip);
            }
            for shaped in &pieces {
                self.draw_fill(
                    shaped.placed,
                    shaped.shape.as_ref(),
                    scale,
                    frame,
                    Border::Boxed,
                    clip,
                );
            }
        } else {
            for shaped in &pieces {
                self.draw_shadow(shaped.placed, shaped.shape.as_ref(), scale, frame, clip);
            }
            for shaped in &pieces {
                self.draw_outline(shaped.placed, shaped.shape.as_ref(), scale, frame, clip);
            }
            for shaped in &pieces {
                self.draw_fill(
                    shaped.placed,
                    shaped.shape.as_ref(),
                    scale,
                    frame,
                    Border::Outlined,
                    clip,
                );
            }
        }
    }

    /// The piece's text shaped, with its decorations.
    fn shape(&mut self, style: &RunStyle, scale: &Scale, piece: &Piece) -> Option<Shape> {
        let metrics = self.fonts.metrics(style);
        let em = style.font_size * scale.y * metrics.em_per_size;
        let shaped = self
            .fonts
            .shape(style, em, style.spacing * scale.y, &piece.text);
        #[expect(clippy::cast_possible_truncation, reason = "pixel widths in f32")]
        let width = shaped.width as f32;
        let mut builder = PathBuilder::new();
        if let Some(path) = &shaped.path {
            builder.push_path(path);
        }
        raster_geometry::decorations(&mut builder, style, scale, width);
        Some(Shape {
            path: builder.finish()?,
            width,
        })
    }

    /// The piece's space to frame pixels: moved by `offset`, turned as
    /// its style asks, at its place on the line, scaled by
    /// `\fscx`/`\fscy`.
    fn placement(placed: Placed<'_>, frame: EventFrame, offset: Point) -> Transform {
        let matrix = raster_geometry::turned(placed.style, frame.origin, offset)
            .then(Affine::translation(placed.piece.x, placed.line.baseline))
            .then(Affine::scaling(
                placed.style.scale_x / 100.0,
                placed.style.scale_y / 100.0,
            ));
        raster_geometry::transform(matrix)
    }

    fn draw_fill(
        &mut self,
        placed: Placed<'_>,
        shape: Option<&Shape>,
        scale: &Scale,
        frame: EventFrame,
        border: Border,
        clip: Option<&PixelClip>,
    ) {
        let Some(shape) = shape else {
            return;
        };
        let style = placed.style;
        let blur =
            if border == Border::Outlined && raster_geometry::border_width(style, scale) > 0.0 {
                0.0
            } else {
                raster_geometry::blur_radius(style, scale)
            };
        let placement = Self::placement(placed, frame, NOWHERE);
        let split = style.sweep.map_or(shape.width + FAR, |sweep| {
            #[expect(clippy::cast_possible_truncation, reason = "pixel widths in f32")]
            let sweep = sweep as f32;
            shape.width * sweep
        });
        // Sung (or plain) text left of the split, the rest still to come.
        for (color, from, to) in [
            (style.color(ColorSlot::Primary), -FAR, split),
            (style.color(ColorSlot::Secondary), split, shape.width + FAR),
        ] {
            let opacity = color.opacity(frame.fade);
            if opacity <= 0.0 || to <= from {
                continue;
            }
            let Some(side) = Rect::from_ltrb(from, -FAR, to, FAR)
                .map(PathBuilder::from_rect)
                .and_then(|path| path.transform(placement))
            else {
                continue;
            };
            let Some(path) = shape.path.clone().transform(placement) else {
                continue;
            };
            let Some(mut coverage) = self.coverage(&path, blur) else {
                continue;
            };
            coverage.fill(&path);
            coverage.intersect(&side);
            coverage.blur(blur);
            coverage.paint(&mut self.frame, color, opacity, clip);
        }
    }

    fn draw_outline(
        &mut self,
        placed: Placed<'_>,
        shape: Option<&Shape>,
        scale: &Scale,
        frame: EventFrame,
        clip: Option<&PixelClip>,
    ) {
        let style = placed.style;
        let border = raster_geometry::border_width(style, scale);
        let color = style.color(ColorSlot::Outline);
        let opacity = color.opacity(frame.fade);
        let Some(shape) = shape.filter(|_| border > 0.0 && opacity > 0.0) else {
            return;
        };
        let placement = Self::placement(placed, frame, NOWHERE);
        let Some(stroked) = raster_geometry::stroked(&shape.path, style, border) else {
            return;
        };
        let (Some(stroked), Some(path)) = (
            stroked.transform(placement),
            shape.path.clone().transform(placement),
        ) else {
            return;
        };
        let blur = raster_geometry::blur_radius(style, scale);
        let Some(mut coverage) = self.coverage(&stroked, blur) else {
            return;
        };
        coverage.fill(&stroked);
        coverage.fill(&path);
        // The text's inside stays clear (libass cuts it out).
        coverage.cut(&path);
        coverage.blur(blur);
        coverage.paint(&mut self.frame, color, opacity, clip);
    }

    fn draw_shadow(
        &mut self,
        placed: Placed<'_>,
        shape: Option<&Shape>,
        scale: &Scale,
        frame: EventFrame,
        clip: Option<&PixelClip>,
    ) {
        let style = placed.style;
        let offset = Point {
            x: style.shadow_x * scale.border,
            y: style.shadow_y * scale.border,
        };
        let color = style.color(ColorSlot::Back);
        let opacity = color.opacity(frame.fade);
        let Some(shape) = shape.filter(|_| (offset.x != 0.0 || offset.y != 0.0) && opacity > 0.0)
        else {
            return;
        };
        let placement = Self::placement(placed, frame, offset);
        let border = raster_geometry::border_width(style, scale);
        let outline = if border > 0.0 {
            raster_geometry::stroked(&shape.path, style, border)
                .and_then(|path| path.transform(placement))
        } else {
            None
        };
        let Some(path) = shape.path.clone().transform(placement) else {
            return;
        };
        let blur = raster_geometry::blur_radius(style, scale);
        let Some(mut coverage) = self.coverage(outline.as_ref().unwrap_or(&path), blur) else {
            return;
        };
        coverage.fill(&path);
        if let Some(outline) = &outline {
            coverage.fill(outline);
        }
        coverage.blur(blur);
        coverage.paint(&mut self.frame, color, opacity, clip);
    }

    /// BorderStyle 3: a box behind each line in the outline colour, its
    /// shadow in the back colour, turned as the line's first run.
    fn draw_boxes(
        &mut self,
        event: &StyledEvent,
        line: &Line,
        scale: &Scale,
        frame: EventFrame,
        clip: Option<&PixelClip>,
    ) {
        let Some(style) = line
            .pieces
            .first()
            .and_then(|piece| run_style(event, piece))
        else {
            return;
        };
        let border = raster_geometry::border_width(style, scale);
        let shadow = Point {
            x: style.shadow_x * scale.border,
            y: style.shadow_y * scale.border,
        };
        #[expect(clippy::cast_possible_truncation, reason = "pixel sizes in f32")]
        let Some(rect) = Rect::from_xywh(
            (line.left - border) as f32,
            (line.top - border) as f32,
            (line.width + 2.0 * border) as f32,
            (line.height + 2.0 * border) as f32,
        ) else {
            return;
        };
        let mut boxes = vec![(style.color(ColorSlot::Outline), NOWHERE)];
        if shadow.x != 0.0 || shadow.y != 0.0 {
            boxes.insert(0, (style.color(ColorSlot::Back), shadow));
        }
        for (color, offset) in boxes {
            let opacity = color.opacity(frame.fade);
            let placement =
                raster_geometry::transform(raster_geometry::turned(style, frame.origin, offset));
            let Some(path) = PathBuilder::from_rect(rect).transform(placement) else {
                continue;
            };
            if let Some(mut coverage) = self.coverage(&path, 0.0) {
                coverage.fill(&path);
                coverage.paint(&mut self.frame, color, opacity, clip);
            }
        }
    }

    /// An empty coverage region around `path` with room for `blur`.
    fn coverage(&self, path: &Path, blur: f64) -> Option<RasterCoverage> {
        #[expect(clippy::cast_possible_truncation, reason = "pixel padding in f32")]
        let pad = (blur * 3.0) as f32 + 2.0;
        RasterCoverage::new(path.bounds(), pad, self.frame.width(), self.frame.height())
    }
}

impl TextMeasure for RasterCanvas {
    fn width(&mut self, style: &RunStyle, scale: &Scale, text: &str) -> f64 {
        let metrics = self.fonts.metrics(style);
        let em = style.font_size * scale.y * metrics.em_per_size;
        self.fonts
            .shape(style, em, style.spacing * scale.y, text)
            .width
    }

    fn ascent_ratio(&mut self, style: &RunStyle) -> f64 {
        self.fonts.metrics(style).ascent_ratio
    }
}

fn run_style<'a>(event: &'a StyledEvent, piece: &Piece) -> Option<&'a RunStyle> {
    match event.items.get(piece.item)? {
        TextItem::Run(run) => Some(&run.style),
        TextItem::Break => None,
    }
}
