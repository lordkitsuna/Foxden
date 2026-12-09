//! `AssRasterizer`: an ASS track drawn into RGBA bitmaps for burn-in
//! (ADR 0058), as ffmpeg's `subtitles=` filter has libass draw it over a
//! video of the frame's size: the events showing at a moment, laid out,
//! moved out of each other's way and drawn, cropped to what was drawn.

use crate::ass_layout::Scale;
use crate::ass_script::AssScript;
use crate::ass_track::AssTrack;
use crate::raster_canvas::RasterCanvas;
use crate::raster_fonts::RasterFonts;

/// A track and the frame it is drawn into.
pub struct AssRasterizer {
    track: AssTrack,
    canvas: RasterCanvas,
    drawn: Option<DrawnMoment>,
}

/// What a drawn frame showed.
#[derive(Debug, Clone, PartialEq, Eq)]
struct DrawnMoment {
    /// The events showing, by index.
    events: Vec<usize>,
    /// The moment (milliseconds), when one of them is animated.
    animated_at: Option<i64>,
}

/// Straight-alpha RGBA pixels placed on the frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RgbaBitmap {
    /// The top left corner on the frame (pixels).
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    /// `width * height` pixels of R, G, B, A, rows top down.
    pub rgba: Vec<u8>,
}

/// What a moment needs drawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RasterFrame {
    /// The same as the moment drawn before.
    Unchanged,
    /// Nothing shows.
    Empty,
    /// What shows, to draw over the frame.
    Bitmap(RgbaBitmap),
}

impl AssRasterizer {
    /// Draws `script` over a `width` by `height` frame with `fonts`.
    ///
    /// # Panics
    /// The size is zero.
    pub fn new(script: &AssScript, width: u32, height: u32, fonts: RasterFonts) -> Self {
        Self {
            track: AssTrack::new(script),
            canvas: RasterCanvas::new(width, height, fonts),
            drawn: None,
        }
    }

    /// Makes the next `render` draw what shows even when it is what was
    /// drawn last (for a new picture to draw over).
    pub fn forget(&mut self) {
        self.drawn = None;
    }

    /// The subtitles at `time` (seconds).
    pub fn render(&mut self, time: f64) -> RasterFrame {
        let active = self.track.active(time);
        #[expect(clippy::cast_possible_truncation, reason = "times in milliseconds")]
        let animated_at = self
            .track
            .is_animated(&active)
            .then_some((time * 1000.0).round() as i64);
        let moment = DrawnMoment {
            events: active,
            animated_at,
        };
        if self.drawn.as_ref() == Some(&moment) {
            return RasterFrame::Unchanged;
        }
        let empty = moment.events.is_empty();
        self.drawn = Some(moment);
        if empty {
            // Shifts are forgotten as events end.
            let scale = self.scale();
            self.track.shown(time, &scale, &mut self.canvas);
            return RasterFrame::Empty;
        }
        self.canvas.clear();
        let scale = self.scale();
        for shown in self.track.shown(time, &scale, &mut self.canvas) {
            self.canvas.draw(&shown.event, &shown.layout, &scale, time);
        }
        self.cropped()
            .map_or(RasterFrame::Empty, RasterFrame::Bitmap)
    }

    fn scale(&self) -> Scale {
        let width = f64::from(self.canvas.frame.width());
        let height = f64::from(self.canvas.frame.height());
        self.track.scale(width, height, height)
    }

    /// The drawn part of the frame, straight alpha.
    fn cropped(&self) -> Option<RgbaBitmap> {
        let frame = &self.canvas.frame;
        let width = frame.width() as usize;
        let data = frame.data();
        let (mut left, mut top, mut right, mut bottom) = (usize::MAX, usize::MAX, 0, 0);
        for (index, pixel) in data.as_chunks::<4>().0.iter().enumerate() {
            if pixel[3] != 0 {
                let (x, y) = (index % width, index / width);
                left = left.min(x);
                right = right.max(x + 1);
                top = top.min(y);
                bottom = bottom.max(y + 1);
            }
        }
        if right <= left {
            return None;
        }
        let mut rgba = Vec::with_capacity((right - left) * (bottom - top) * 4);
        for y in top..bottom {
            for pixel in data[(y * width + left) * 4..(y * width + right) * 4]
                .as_chunks::<4>()
                .0
            {
                rgba.extend_from_slice(&unpremultiplied(*pixel));
            }
        }
        Some(RgbaBitmap {
            x: u32::try_from(left).ok()?,
            y: u32::try_from(top).ok()?,
            width: u32::try_from(right - left).ok()?,
            height: u32::try_from(bottom - top).ok()?,
            rgba,
        })
    }
}

/// A premultiplied pixel with straight alpha.
fn unpremultiplied(pixel: [u8; 4]) -> [u8; 4] {
    let alpha = pixel[3];
    if alpha == 0 {
        return [0; 4];
    }
    let channel = |value: u8| {
        let straight = (u16::from(value) * 255 + u16::from(alpha) / 2) / u16::from(alpha);
        u8::try_from(straight.min(255)).unwrap_or(u8::MAX)
    };
    [
        channel(pixel[0]),
        channel(pixel[1]),
        channel(pixel[2]),
        alpha,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A BorderStyle 3 event (its box draws without fonts) from 1 s to
    /// 2 s, and a fading one from 3 s to 4 s.
    fn rasterizer() -> AssRasterizer {
        let script = AssScript::parse(
            "[Script Info]\nPlayResX: 100\nPlayResY: 50\n\n[V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, OutlineColour, BackColour, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV\nStyle: Box,Sans,10,&H00FFFFFF,&H400000FF,&H00000000,3,2,0,5,0,0,0\n\n[Events]\nFormat: Layer, Start, End, Style, Text\nDialogue: 0,0:00:01.00,0:00:02.00,Box,x\nDialogue: 0,0:00:03.00,0:00:04.00,Box,{\\fad(500,0)}x\n",
        );
        AssRasterizer::new(&script, 200, 100, RasterFonts::empty())
    }

    #[test]
    fn frames_are_drawn_only_when_they_change() {
        let mut rasterizer = rasterizer();
        assert_eq!(
            rasterizer.render(0.5),
            RasterFrame::Empty,
            "nothing shows yet"
        );
        assert_eq!(
            rasterizer.render(0.6),
            RasterFrame::Unchanged,
            "still nothing"
        );
        assert!(
            matches!(rasterizer.render(1.5), RasterFrame::Bitmap(_)),
            "the box shows"
        );
        assert_eq!(
            rasterizer.render(1.6),
            RasterFrame::Unchanged,
            "a still event"
        );
        assert_eq!(rasterizer.render(2.5), RasterFrame::Empty, "it ended");
        assert!(
            matches!(rasterizer.render(3.1), RasterFrame::Bitmap(_)),
            "fading in"
        );
        assert!(
            matches!(rasterizer.render(3.2), RasterFrame::Bitmap(_)),
            "a fading event changes every moment"
        );
    }

    #[test]
    fn bitmaps_are_cropped_with_straight_alpha() {
        let mut rasterizer = rasterizer();
        let RasterFrame::Bitmap(bitmap) = rasterizer.render(1.5) else {
            panic!("the box shows at 1.5 s");
        };
        assert!(
            bitmap.width < 200 && bitmap.height < 100,
            "cropped to the box: {}x{}",
            bitmap.width,
            bitmap.height
        );
        assert_eq!(
            bitmap.rgba.len(),
            (bitmap.width * bitmap.height * 4) as usize,
            "RGBA pixels"
        );
        let centre = ((bitmap.height / 2 * bitmap.width + bitmap.width / 2) * 4) as usize;
        let pixel = &bitmap.rgba[centre..centre + 4];
        assert_eq!(
            pixel[..3],
            [255, 0, 0],
            "the outline colour (&H..0000FF is red), not premultiplied"
        );
        assert!(
            pixel[3].abs_diff(191) <= 1,
            "alpha &H40 is 75% opaque: {}",
            pixel[3]
        );
    }
}
