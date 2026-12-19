//! `RasterCoverage`: how much of each pixel of a region a shape covers, the
//! raster backend's equivalent of the canvas's scratch layer (ADR 0058):
//! filled from paths, cut, blurred and painted into the frame in one
//! colour.

use tiny_skia::FillRule;
use tiny_skia::Mask;
use tiny_skia::Path;
use tiny_skia::Pixmap;
use tiny_skia::Rect;
use tiny_skia::Transform;

use crate::ass_color::AssColor;

/// A shape's coverage over a region of the frame.
pub struct RasterCoverage {
    left: i32,
    top: i32,
    mask: Mask,
}

/// A rectangle of the frame events are drawn only inside (or, inverse,
/// only outside), in frame pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PixelClip {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
    pub inverse: bool,
}

impl PixelClip {
    /// Whether the pixel at `x`, `y` is drawn.
    fn admits(&self, x: i32, y: i32) -> bool {
        let (x, y) = (f64::from(x) + 0.5, f64::from(y) + 0.5);
        let inside = x >= self.left && x < self.right && y >= self.top && y < self.bottom;
        inside != self.inverse
    }
}

impl RasterCoverage {
    /// An empty region around `bounds` (frame pixels) with `pad` pixels
    /// more on each side, within a `width` by `height` frame; `None`
    /// when nothing of it is in the frame.
    pub fn new(bounds: Rect, pad: f32, width: u32, height: u32) -> Option<Self> {
        let frame_width = i32::try_from(width).ok()?;
        let frame_height = i32::try_from(height).ok()?;
        #[expect(clippy::cast_possible_truncation, reason = "pixel bounds")]
        let (left, top, right, bottom) = (
            ((bounds.left() - pad).floor() as i32).max(0),
            ((bounds.top() - pad).floor() as i32).max(0),
            ((bounds.right() + pad).ceil() as i32).min(frame_width),
            ((bounds.bottom() + pad).ceil() as i32).min(frame_height),
        );
        let region_width = u32::try_from(right - left).ok()?;
        let region_height = u32::try_from(bottom - top).ok()?;
        Some(Self {
            left,
            top,
            mask: Mask::new(region_width, region_height)?,
        })
    }

    /// From the region's corner to the frame's.
    #[expect(clippy::cast_precision_loss, reason = "pixel offsets")]
    fn to_region(&self) -> Transform {
        Transform::from_translate(-self.left as f32, -self.top as f32)
    }

    /// Adds `path` (frame pixels).
    pub fn fill(&mut self, path: &Path) {
        let transform = self.to_region();
        self.mask
            .fill_path(path, FillRule::Winding, true, transform);
    }

    /// Keeps only what `path` (frame pixels) covers too.
    pub fn intersect(&mut self, path: &Path) {
        let transform = self.to_region();
        self.mask
            .intersect_path(path, FillRule::Winding, true, transform);
    }

    /// Takes `path`'s coverage (frame pixels) away.
    pub fn cut(&mut self, path: &Path) {
        let Some(mut cut) = Mask::new(self.mask.width(), self.mask.height()) else {
            return;
        };
        cut.fill_path(path, FillRule::Winding, true, self.to_region());
        for (kept, taken) in self.mask.data_mut().iter_mut().zip(cut.data()) {
            *kept = kept.saturating_sub(*taken);
        }
    }

    /// A Gaussian blur of standard deviation `sigma` pixels.
    pub fn blur(&mut self, sigma: f64) {
        if sigma < 0.01 {
            return;
        }
        let width = self.mask.width() as usize;
        let height = self.mask.height() as usize;
        let kernel = gaussian_kernel(sigma, width.max(height));
        let mut values: Vec<f32> = self
            .mask
            .data()
            .iter()
            .map(|value| f32::from(*value))
            .collect();
        let mut line = Vec::new();
        for row in 0..height {
            line.clear();
            line.extend((0..width).map(|column| values[row * width + column]));
            for column in 0..width {
                values[row * width + column] = convolve(&line, column, &kernel);
            }
        }
        for column in 0..width {
            line.clear();
            line.extend((0..height).map(|row| values[row * width + column]));
            for row in 0..height {
                values[row * width + column] = convolve(&line, row, &kernel);
            }
        }
        for (target, value) in self.mask.data_mut().iter_mut().zip(values) {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "clamped to 0-255"
            )]
            let byte = value.round().clamp(0.0, 255.0) as u8;
            *target = byte;
        }
    }

    /// Paints `color` at `opacity` where the shape is, over what the
    /// frame has (source over, premultiplied), inside `clip`.
    pub fn paint(
        &self,
        frame: &mut Pixmap,
        color: AssColor,
        opacity: f64,
        clip: Option<&PixelClip>,
    ) {
        if opacity <= 0.0 {
            return;
        }
        let frame_width = frame.width() as usize;
        let width = self.mask.width() as usize;
        #[expect(clippy::cast_possible_truncation, reason = "opacity in f32")]
        let opacity = opacity as f32;
        let channels = [color.red, color.green, color.blue].map(f32::from);
        let data = frame.data_mut();
        for (index, coverage) in self.mask.data().iter().enumerate() {
            if *coverage == 0 {
                continue;
            }
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_possible_wrap,
                reason = "region sizes fit"
            )]
            let (x, y) = (
                self.left + (index % width) as i32,
                self.top + (index / width) as i32,
            );
            if clip.is_some_and(|clip| !clip.admits(x, y)) {
                continue;
            }
            let alpha = f32::from(*coverage) / 255.0 * opacity;
            #[expect(clippy::cast_sign_loss, reason = "inside the frame")]
            let at = (y as usize * frame_width + x as usize) * 4;
            let pixel = &mut data[at..at + 4];
            for (channel, value) in pixel.iter_mut().zip(channels) {
                *channel = blend(*channel, value * alpha, alpha);
            }
            pixel[3] = blend(pixel[3], 255.0 * alpha, alpha);
        }
    }
}

/// Source over for one premultiplied channel.
fn blend(target: u8, source: f32, alpha: f32) -> u8 {
    let value = source + f32::from(target) * (1.0 - alpha);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to 0-255"
    )]
    let byte = value.round().clamp(0.0, 255.0) as u8;
    byte
}

/// A normalised Gaussian kernel reaching three deviations out.
/// The weights of a Gaussian of `sigma` out to three of it, but no
/// further than `longest` (the region's longer side: weights past it fall
/// outside the region, and a huge `\blur` would ask for billions).
fn gaussian_kernel(sigma: f64, longest: usize) -> Vec<f32> {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a saturating cast, capped by the region"
    )]
    let radius = ((sigma * 3.0).ceil() as usize).min(longest);
    let mut kernel = Vec::with_capacity(radius * 2 + 1);
    for offset in 0..=radius * 2 {
        #[expect(clippy::cast_precision_loss, reason = "small offsets")]
        let distance = offset as f64 - radius as f64;
        kernel.push((-(distance * distance) / (2.0 * sigma * sigma)).exp());
    }
    let total: f64 = kernel.iter().sum();
    #[expect(clippy::cast_possible_truncation, reason = "weights in f32")]
    let kernel = kernel
        .into_iter()
        .map(|weight| (weight / total) as f32)
        .collect();
    kernel
}

/// The kernel's weighted sum around `at` (zero outside the line).
fn convolve(line: &[f32], at: usize, kernel: &[f32]) -> f32 {
    let radius = kernel.len() / 2;
    let mut sum = 0.0;
    for (offset, weight) in kernel.iter().enumerate() {
        if let Some(value) = (at + offset)
            .checked_sub(radius)
            .and_then(|index| line.get(index))
        {
            sum += value * weight;
        }
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_huge_blur_stays_within_the_region() {
        let bounds = Rect::from_xywh(10.0, 10.0, 20.0, 20.0).expect("a rectangle");
        let mut coverage = RasterCoverage::new(bounds, 0.0, 64, 64).expect("a region");
        coverage.blur(1e12);
        assert_eq!(gaussian_kernel(1e12, 20).len(), 41);
        assert_eq!(gaussian_kernel(1.0, 20).len(), 7);
    }
}
