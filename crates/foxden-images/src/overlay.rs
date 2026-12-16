//! `Overlays`: what `SkiaEncoder.EncodeImage` draws over a resized image:
//! a background colour under it, a blur, a darkening foreground layer,
//! and the unplayed count and played percentage indicators.
//!
//! Drawn here with plain anti-aliased shapes. The count's digits are
//! seven-segment strokes centred in the badge rather than text in a
//! system font, so no font is needed; the look differs a little from
//! Jellyfin's (pixels only, ADR 0012).

use std::fmt::Write;

use image::Rgba;
use image::RgbaImage;
use thiserror::Error;

/// The badge's centre distance from the top and right edges, and radius.
const BADGE_OFFSET: f32 = 38.0;
const BADGE_RADIUS: f32 = 20.0;
const BADGE_COLOR: [u8; 4] = [0x00, 0xA4, 0xDC, 0xCC];
const TEXT_COLOR: [u8; 4] = [255, 255, 255, 255];
/// The played bar's height and colours.
const BAR_HEIGHT: u32 = 8;
const BAR_BACKGROUND: [u8; 4] = [0, 0, 0, 0x99];
const BAR_FOREGROUND: [u8; 4] = [0x00, 0xA4, 0xDC, 0xFF];
/// Jellyfin's foreground opacity when the value does not parse.
const DEFAULT_FOREGROUND_OPACITY: f64 = 0.4;

/// The overlay parameters of an image request.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Overlays {
    /// Blur sigma in pixels.
    pub blur: Option<u32>,
    /// A colour (`#RGB`, `#ARGB`, `#RRGGBB`, `#AARRGGBB`, `#` optional).
    pub background_color: Option<String>,
    /// The opacity of the image under a black layer (`0.4` darkens to
    /// 40 %); any other text counts as 0.4.
    pub foreground_layer: Option<String>,
    /// 0 to 100; 0 draws no bar.
    pub percent_played: f64,
    pub unplayed_count: Option<u32>,
}

/// A colour that does not parse.
#[derive(Debug, Error)]
#[error("invalid colour {0:?}")]
pub struct ColorError(String);

impl Overlays {
    /// Whether nothing is drawn.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.blur.is_none_or(|blur| blur == 0)
            && present(self.background_color.as_deref()).is_none()
            && present(self.foreground_layer.as_deref()).is_none()
            && self.percent_played <= 0.0
            && self.unplayed_count.is_none()
    }

    /// Appends the overlay parameters to a cache name.
    pub fn add_to_cache_name(&self, name: &mut String) {
        if self.percent_played > 0.0 {
            let _ = write!(name, ",p={}", self.percent_played);
        }
        if let Some(count) = self.unplayed_count {
            let _ = write!(name, ",u={count}");
        }
        if let Some(blur) = self.blur {
            let _ = write!(name, ",blur={blur}");
        }
        if let Some(color) = present(self.background_color.as_deref()) {
            let _ = write!(name, ",b={color}");
        }
        if let Some(layer) = present(self.foreground_layer.as_deref()) {
            let _ = write!(name, ",fl={layer}");
        }
    }

    /// Draws the overlays around `image` (already resized).
    ///
    /// # Errors
    /// The background colour does not parse (Jellyfin then sends the
    /// original image).
    pub fn draw(&self, image: &RgbaImage) -> Result<RgbaImage, ColorError> {
        let background = present(self.background_color.as_deref())
            .map(parse_color)
            .transpose()?;
        let (width, height) = image.dimensions();
        let mut canvas = RgbaImage::from_pixel(width, height, Rgba(background.unwrap_or([0; 4])));
        let blurred;
        let picture = match self.blur.filter(|&blur| blur > 0) {
            Some(blur) => {
                blurred = image::imageops::fast_blur(image, blur as f32);
                &blurred
            }
            None => image,
        };
        for (x, y, pixel) in picture.enumerate_pixels() {
            blend(&mut canvas, x, y, pixel.0, 1.0);
        }
        if let Some(layer) = present(self.foreground_layer.as_deref()) {
            let opacity = layer
                .trim()
                .parse::<f64>()
                .unwrap_or(DEFAULT_FOREGROUND_OPACITY);
            let alpha = ((1.0 - opacity) * 255.0).clamp(0.0, 255.0) as u8;
            fill_rect(&mut canvas, 0, 0, width, height, [0, 0, 0, alpha]);
        }
        if let Some(count) = self.unplayed_count {
            draw_badge(&mut canvas, count);
        }
        if self.percent_played > 0.0 {
            draw_bar(&mut canvas, self.percent_played);
        }
        Ok(canvas)
    }
}

fn present(value: Option<&str>) -> Option<&str> {
    value.filter(|value| !value.trim().is_empty())
}

/// `SKColor.Parse`: RGBA bytes.
fn parse_color(text: &str) -> Result<[u8; 4], ColorError> {
    let hex = text.trim().trim_start_matches('#');
    let invalid = || ColorError(text.to_owned());
    let digits: Vec<u8> = hex
        .chars()
        .map(|digit| {
            digit
                .to_digit(16)
                .and_then(|value| u8::try_from(value).ok())
        })
        .collect::<Option<_>>()
        .ok_or_else(invalid)?;
    let pair = |at: usize| digits[at] * 16 + digits[at + 1];
    let [a, r, g, b] = match digits.len() {
        3 => [15, digits[0], digits[1], digits[2]].map(|value| value * 17),
        4 => [digits[0], digits[1], digits[2], digits[3]].map(|value| value * 17),
        6 => [255, pair(0), pair(2), pair(4)],
        8 => [pair(0), pair(2), pair(4), pair(6)],
        _ => return Err(invalid()),
    };
    Ok([r, g, b, a])
}

/// Paints `color` over the pixel with `coverage` (0 to 1), source over.
fn blend(canvas: &mut RgbaImage, x: u32, y: u32, color: [u8; 4], coverage: f32) {
    let source_alpha = f32::from(color[3]) / 255.0 * coverage.clamp(0.0, 1.0);
    if source_alpha <= 0.0 {
        return;
    }
    let pixel = canvas.get_pixel_mut(x, y);
    let target_alpha = f32::from(pixel[3]) / 255.0;
    let alpha = source_alpha + target_alpha * (1.0 - source_alpha);
    for channel in 0..3 {
        let mixed = (f32::from(color[channel]) * source_alpha
            + f32::from(pixel[channel]) * target_alpha * (1.0 - source_alpha))
            / alpha;
        pixel[channel] = mixed.round().clamp(0.0, 255.0) as u8;
    }
    pixel[3] = (alpha * 255.0).round().clamp(0.0, 255.0) as u8;
}

/// Fills the pixels from (`left`, `top`) up to, not including, (`right`,
/// `bottom`), clipped to the canvas.
fn fill_rect(canvas: &mut RgbaImage, left: u32, top: u32, right: u32, bottom: u32, color: [u8; 4]) {
    let (width, height) = canvas.dimensions();
    for y in top..bottom.min(height) {
        for x in left..right.min(width) {
            blend(canvas, x, y, color, 1.0);
        }
    }
}

/// `PercentPlayedDrawer`: a dark bar along the bottom, filled from the
/// left by the played share (clipped to the image).
fn draw_bar(canvas: &mut RgbaImage, percent: f64) {
    let (width, height) = canvas.dimensions();
    let end_x = width.saturating_sub(1);
    let top = height.saturating_sub(1).saturating_sub(BAR_HEIGHT);
    fill_rect(canvas, 0, top, end_x, height, BAR_BACKGROUND);
    let played = (f64::from(end_x) * percent / 100.0).round_ties_even() as u32;
    fill_rect(canvas, 0, top, played, height, BAR_FOREGROUND);
}

/// `UnplayedCountIndicator`: a round badge near the top right corner with
/// the count.
fn draw_badge(canvas: &mut RgbaImage, count: u32) {
    let center_x = canvas.width() as f32 - BADGE_OFFSET;
    let center = (center_x, BADGE_OFFSET);
    paint_shape(canvas, BADGE_COLOR, center, BADGE_RADIUS + 1.0, |x, y| {
        BADGE_RADIUS + 0.5 - (x - center.0).hypot(y - center.1)
    });
    let text = count.to_string();
    // Jellyfin's 24 px font, 18 px from three digits on.
    let glyph_height: f32 = if text.len() >= 3 { 12.0 } else { 17.0 };
    let glyph_width = glyph_height * 0.55;
    let gap = glyph_height * 0.25;
    let stroke = glyph_height / 6.0;
    let digits = text.len() as f32;
    let total = digits * glyph_width + (digits - 1.0) * gap;
    let mut left = center.0 - total / 2.0;
    let top = center.1 - glyph_height / 2.0;
    for digit in text.bytes() {
        let segments = digit_segments(digit - b'0', left, top, glyph_width, glyph_height);
        let middle = (left + glyph_width / 2.0, center.1);
        paint_shape(canvas, TEXT_COLOR, middle, glyph_height, |x, y| {
            let distance = segments
                .iter()
                .map(|segment| segment.distance(x, y))
                .fold(f32::MAX, f32::min);
            stroke / 2.0 + 0.5 - distance
        });
        left += glyph_width + gap;
    }
}

/// Paints the pixels within `reach` of `center` by their coverage
/// (`coverage(x, y)` at the pixel's centre, clamped to 0..1).
fn paint_shape(
    canvas: &mut RgbaImage,
    color: [u8; 4],
    center: (f32, f32),
    reach: f32,
    coverage: impl Fn(f32, f32) -> f32,
) {
    let (width, height) = canvas.dimensions();
    let low = |value: f32| (value - reach).floor().max(0.0) as u32;
    let high = |value: f32, limit: u32| ((value + reach).ceil().max(0.0) as u32).min(limit);
    for y in low(center.1)..high(center.1, height) {
        for x in low(center.0)..high(center.0, width) {
            let covered = coverage(x as f32 + 0.5, y as f32 + 0.5);
            if covered > 0.0 {
                blend(canvas, x, y, color, covered);
            }
        }
    }
}

/// A stroke from one point to another.
#[derive(Debug, Clone, Copy)]
struct Segment {
    from: (f32, f32),
    to: (f32, f32),
}

impl Segment {
    fn distance(self, x: f32, y: f32) -> f32 {
        let (dx, dy) = (self.to.0 - self.from.0, self.to.1 - self.from.1);
        let length = dx * dx + dy * dy;
        let along = if length == 0.0 {
            0.0
        } else {
            (((x - self.from.0) * dx + (y - self.from.1) * dy) / length).clamp(0.0, 1.0)
        };
        (x - (self.from.0 + along * dx)).hypot(y - (self.from.1 + along * dy))
    }
}

/// The lit segments of a seven-segment digit in the box at (`left`,
/// `top`).
fn digit_segments(digit: u8, left: f32, top: f32, width: f32, height: f32) -> Vec<Segment> {
    // a: top, b: top right, c: bottom right, d: bottom, e: bottom left,
    // f: top left, g: middle.
    const LIT: [&str; 10] = [
        "abcdef", "bc", "abged", "abgcd", "fgbc", "afgcd", "afgedc", "abc", "abcdefg", "abcdfg",
    ];
    let (right, bottom, middle) = (left + width, top + height, top + height / 2.0);
    let segment = |from, to| Segment { from, to };
    let mut segments = Vec::new();
    for name in LIT[usize::from(digit.min(9))].chars() {
        segments.push(match name {
            'a' => segment((left, top), (right, top)),
            'b' => segment((right, top), (right, middle)),
            'c' => segment((right, middle), (right, bottom)),
            'd' => segment((left, bottom), (right, bottom)),
            'e' => segment((left, middle), (left, bottom)),
            'f' => segment((left, top), (left, middle)),
            _ => segment((left, middle), (right, middle)),
        });
    }
    segments
}

#[cfg(test)]
mod tests {
    use image::Rgba;
    use image::RgbaImage;

    use super::Overlays;

    #[test]
    fn colours_parse_like_skia() {
        assert_eq!(super::parse_color("#000").expect("parses"), [0, 0, 0, 255]);
        assert_eq!(
            super::parse_color("8f00").expect("parses"),
            [255, 0, 0, 136]
        );
        assert_eq!(
            super::parse_color("#102030").expect("parses"),
            [16, 32, 48, 255]
        );
        assert_eq!(
            super::parse_color("80102030").expect("parses"),
            [16, 32, 48, 128]
        );
        assert!(super::parse_color("#12345").is_err());
        assert!(super::parse_color("red").is_err());
    }

    fn white(width: u32, height: u32) -> RgbaImage {
        RgbaImage::from_pixel(width, height, Rgba([255, 255, 255, 255]))
    }

    #[test]
    fn empty_overlays_draw_nothing() {
        let overlays = Overlays {
            blur: Some(0),
            background_color: Some(" ".to_owned()),
            ..Overlays::default()
        };
        assert!(overlays.is_empty());
        assert!(
            !Overlays {
                unplayed_count: Some(0),
                ..Overlays::default()
            }
            .is_empty()
        );
        let image = white(20, 20);
        assert_eq!(overlays.draw(&image).expect("draws"), image);
    }

    #[test]
    fn a_background_shows_through_transparency() {
        let clear = RgbaImage::from_pixel(4, 4, Rgba([255, 0, 0, 0]));
        let overlays = Overlays {
            background_color: Some("#0000FF".to_owned()),
            ..Overlays::default()
        };
        let drawn = overlays.draw(&clear).expect("draws");
        assert_eq!(drawn.get_pixel(1, 1).0, [0, 0, 255, 255]);
        let bad = Overlays {
            background_color: Some("#zz".to_owned()),
            ..Overlays::default()
        };
        assert!(bad.draw(&clear).is_err());
    }

    #[test]
    fn the_foreground_layer_darkens() {
        let darken = |layer: &str| {
            let overlays = Overlays {
                foreground_layer: Some(layer.to_owned()),
                ..Overlays::default()
            };
            overlays
                .draw(&white(4, 4))
                .expect("draws")
                .get_pixel(0, 0)
                .0
        };
        assert_eq!(darken("0.4"), [102, 102, 102, 255], "40 % of white");
        assert_eq!(darken("dim"), [102, 102, 102, 255], "0.4 by default");
        assert_eq!(darken("1"), [255, 255, 255, 255]);
    }

    #[test]
    fn blur_softens_edges() {
        let mut image = white(20, 20);
        for y in 0..20 {
            for x in 0..10 {
                image.put_pixel(x, y, Rgba([0, 0, 0, 255]));
            }
        }
        let overlays = Overlays {
            blur: Some(3),
            ..Overlays::default()
        };
        let drawn = overlays.draw(&image).expect("draws");
        let edge = drawn.get_pixel(10, 10).0[0];
        assert!(edge > 0 && edge < 255, "{edge}");
    }

    #[test]
    fn the_played_bar_fills_by_share() {
        let overlays = Overlays {
            percent_played: 50.0,
            ..Overlays::default()
        };
        let drawn = overlays.draw(&white(101, 50)).expect("draws");
        let blue = [0x00, 0xA4, 0xDC, 0xFF];
        assert_eq!(drawn.get_pixel(10, 45).0, blue, "played part");
        assert_eq!(drawn.get_pixel(49, 49).0, blue);
        assert_eq!(
            drawn.get_pixel(50, 45).0,
            [102, 102, 102, 255],
            "rest darkened"
        );
        assert_eq!(
            drawn.get_pixel(100, 45).0,
            [255, 255, 255, 255],
            "last column"
        );
        assert_eq!(
            drawn.get_pixel(10, 40).0,
            [255, 255, 255, 255],
            "above the bar"
        );
    }

    #[test]
    fn the_unplayed_badge_holds_the_count() {
        let overlays = Overlays {
            unplayed_count: Some(8),
            ..Overlays::default()
        };
        let drawn = overlays.draw(&white(200, 100)).expect("draws");
        // The badge's colour beside the digit, the digit's white at its
        // middle bar, untouched white far away.
        let badge = drawn.get_pixel(162 - 15, 38).0;
        assert!(badge[2] > badge[0], "badge blue: {badge:?}");
        assert_eq!(drawn.get_pixel(162, 38).0, [255, 255, 255, 255], "digit");
        assert_eq!(drawn.get_pixel(10, 90).0, [255, 255, 255, 255]);
        let one = Overlays {
            unplayed_count: Some(1),
            ..Overlays::default()
        };
        let drawn = one.draw(&white(200, 100)).expect("draws");
        let middle = drawn.get_pixel(162, 38).0;
        assert!(middle[2] > middle[0], "a 1 has no middle bar: {middle:?}");
        let many = Overlays {
            unplayed_count: Some(123),
            ..Overlays::default()
        };
        let drawn = many.draw(&white(200, 100)).expect("draws");
        let corner = drawn.get_pixel(178, 29).0;
        assert!(
            corner[2] > corner[0],
            "three digits are smaller: {corner:?}"
        );
    }
}
