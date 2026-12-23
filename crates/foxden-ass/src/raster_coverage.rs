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
        let mut values: Vec<f32> = self
            .mask
            .data()
            .iter()
            .map(|value| f32::from(*value))
            .collect();
        // Small blurs (nearly every script's) convolve with the Gaussian
        // itself; past `BOX_BLUR_SIGMA` its cost per pixel grew with
        // sigma (a crafted `\blur` took seconds a frame), and three box
        // passes, whose cost does not, are within a step of it.
        let pass = if sigma <= BOX_BLUR_SIGMA {
            BlurPass::Gaussian(gaussian_kernel(sigma, width.max(height)))
        } else {
            BlurPass::Boxes(box_radii(sigma))
        };
        pass.blur(&mut values, width, height);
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

/// How a line is blurred.
enum BlurPass {
    /// By a Gaussian kernel.
    Gaussian(Vec<f32>),
    /// By three box blurs of these radii.
    Boxes([usize; 3]),
}

impl BlurPass {
    /// Blurs `values` (`width` by `height`) along rows, then columns.
    fn blur(&self, values: &mut [f32], width: usize, height: usize) {
        let mut line = Vec::new();
        let mut out = Vec::new();
        for row in 0..height {
            line.clear();
            line.extend_from_slice(&values[row * width..(row + 1) * width]);
            out.resize(width, 0.0);
            self.line(&mut line, &mut out);
            values[row * width..(row + 1) * width].copy_from_slice(&out);
        }
        for column in 0..width {
            line.clear();
            line.extend((0..height).map(|row| values[row * width + column]));
            out.resize(height, 0.0);
            self.line(&mut line, &mut out);
            for (row, value) in out.iter().enumerate() {
                values[row * width + column] = *value;
            }
        }
    }

    /// `line` blurred into `out` (`line` is scratch afterwards).
    fn line(&self, line: &mut [f32], out: &mut [f32]) {
        match self {
            Self::Gaussian(kernel) => {
                for (at, value) in out.iter_mut().enumerate() {
                    *value = convolve(line, at, kernel);
                }
            }
            Self::Boxes(radii) => {
                for radius in radii {
                    box_pass(line, out, *radius);
                    line.copy_from_slice(out);
                }
            }
        }
    }
}

/// The largest sigma blurred with the Gaussian itself (a 49-tap kernel).
const BOX_BLUR_SIGMA: f64 = 8.0;

/// The radii of three box blurs that together approximate a Gaussian of
/// `sigma` (Wells, "Efficient synthesis of Gaussian filters by cascaded
/// uniform filters", 1986: the widths whose variances add up to sigma's).
fn box_radii(sigma: f64) -> [usize; 3] {
    let passes = 3.0;
    let ideal = (12.0 * sigma * sigma / passes + 1.0).sqrt();
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a saturating cast of a positive width"
    )]
    let mut lower = ideal.floor() as usize;
    if lower.is_multiple_of(2) {
        lower = lower.saturating_sub(1).max(1);
    }
    #[expect(clippy::cast_precision_loss, reason = "a filter width")]
    let lower_width = lower as f64;
    let wanted = (12.0 * sigma * sigma
        - passes * lower_width * lower_width
        - 4.0 * passes * lower_width
        - 3.0 * passes)
        / (-4.0 * lower_width - 4.0);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "0 to 3 passes"
    )]
    let narrow = wanted.round().clamp(0.0, passes) as usize;
    let mut radii = [0; 3];
    for (pass, radius) in radii.iter_mut().enumerate() {
        let width = if pass < narrow { lower } else { lower + 2 };
        *radius = width / 2;
    }
    radii
}

/// The mean of `line` over `radius` on each side of each place (zero
/// outside the line), from running sums: the same cost for any radius.
fn box_pass(line: &[f32], out: &mut [f32], radius: usize) {
    let mut sums = Vec::with_capacity(line.len() + 1);
    sums.push(0.0_f64);
    let mut running = 0.0_f64;
    for value in line {
        running += f64::from(*value);
        sums.push(running);
    }
    #[expect(clippy::cast_precision_loss, reason = "a filter width")]
    let width = (radius * 2 + 1) as f64;
    for (at, value) in out.iter_mut().enumerate() {
        let first = at.saturating_sub(radius);
        let end = (at + radius + 1).min(line.len());
        #[expect(clippy::cast_possible_truncation, reason = "coverage values in f32")]
        let mean = ((sums[end] - sums[first]) / width) as f32;
        *value = mean;
    }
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

    /// The side of the test region.
    const SIDE: usize = 120;

    /// Full coverage in a square in the middle of the region.
    fn square_values() -> Vec<f32> {
        let mut values = vec![0.0; SIDE * SIDE];
        for (index, value) in values.iter_mut().enumerate() {
            let (x, y) = (index % SIDE, index / SIDE);
            if (40..80).contains(&x) && (40..80).contains(&y) {
                *value = 255.0;
            }
        }
        values
    }

    /// The square blurred by `sigma` as `RasterCoverage::blur` does it.
    fn blurred_square(sigma: f64) -> Vec<u8> {
        let bounds = Rect::from_xywh(0.0, 0.0, 120.0, 120.0).expect("a rectangle");
        let mut coverage = RasterCoverage::new(bounds, 0.0, 120, 120).expect("a region");
        assert_eq!(coverage.mask.width() as usize, SIDE);
        for (target, value) in coverage.mask.data_mut().iter_mut().zip(square_values()) {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "0 or 255"
            )]
            let byte = value as u8;
            *target = byte;
        }
        coverage.blur(sigma);
        coverage.mask.data().to_vec()
    }

    #[test]
    fn box_passes_follow_the_gaussian() {
        // Just past the switch, against the Gaussian itself.
        let sigma = BOX_BLUR_SIGMA + 0.5;
        let boxes = blurred_square(sigma);
        let mut reference: Vec<f32> = square_values();
        BlurPass::Gaussian(gaussian_kernel(sigma, SIDE)).blur(&mut reference, SIDE, SIDE);
        let mut largest = 0.0_f32;
        for (actual, expected) in boxes.iter().zip(&reference) {
            largest = largest.max((f32::from(*actual) - expected).abs());
        }
        assert!(largest <= 8.0, "within 8 of 255: {largest}");
    }

    #[test]
    fn a_crafted_blur_costs_no_more_than_a_small_one() {
        // A `\blur` scaled to hundreds of pixels on a 1080p frame.
        let bounds = Rect::from_xywh(0.0, 0.0, 1920.0, 1080.0).expect("a rectangle");
        let mut coverage = RasterCoverage::new(bounds, 0.0, 1920, 1080).expect("a region");
        let started = std::time::Instant::now();
        coverage.blur(375.0);
        assert!(
            started.elapsed() < std::time::Duration::from_secs(20),
            "{:?}",
            started.elapsed()
        );
    }
}
