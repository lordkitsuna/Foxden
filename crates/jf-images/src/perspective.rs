//! `Perspective`: a projective transform, drawn with mipmapped bilinear
//! sampling.

use image::Rgb;
use image::RgbImage;

/// A 3×3 projective matrix that maps source points `(x, y, 1)` to
/// destination points, laid out as Skia's `SKMatrix` rows: scale X, skew X,
/// translate X; skew Y, scale Y, translate Y; perspective 0, 1, 2.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Perspective {
    rows: [[f64; 3]; 3],
}

/// The farthest mip level `draw` samples, where the source shrinks fastest.
const LAST_LEVEL: usize = 2;

impl Perspective {
    pub(crate) const fn new(rows: [[f64; 3]; 3]) -> Self {
        Self { rows }
    }

    /// Draws `source` through the transform onto a black `width` × `height`
    /// image. Each destination pixel samples the source mip level that
    /// matches how much source it covers, so shrunk parts don't alias.
    pub(crate) fn draw(&self, source: RgbImage, width: u32, height: u32) -> RgbImage {
        let inverse = self.inverse();
        let levels = mip_levels(source);
        let mut drawn = RgbImage::new(width, height);
        for (x, y, pixel) in drawn.enumerate_pixels_mut() {
            *pixel = inverse.sample(&levels, f64::from(x) + 0.5, f64::from(y) + 0.5);
        }
        drawn
    }

    fn inverse(&self) -> Self {
        let [[a, b, c], [d, e, f], [g, h, i]] = self.rows;
        let determinant = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g);
        assert!(
            determinant.abs() > f64::EPSILON,
            "a perspective must be invertible"
        );
        let adjugate = [
            [e * i - f * h, c * h - b * i, b * f - c * e],
            [f * g - d * i, a * i - c * g, c * d - a * f],
            [d * h - e * g, b * g - a * h, a * e - b * d],
        ];
        Self::new(adjugate.map(|row| row.map(|value| value / determinant)))
    }

    /// The image of `(x, y)`, or `None` behind the projection.
    fn map(&self, x: f64, y: f64) -> Option<Point> {
        let [first, second, third] = self.rows;
        let w = third[0] * x + third[1] * y + third[2];
        if w <= f64::EPSILON {
            return None;
        }
        Some(Point {
            x: (first[0] * x + first[1] * y + first[2]) / w,
            y: (second[0] * x + second[1] * y + second[2]) / w,
        })
    }

    /// The color at destination `(x, y)`, with `self` the inverse transform.
    fn sample(&self, levels: &[RgbImage], x: f64, y: f64) -> Rgb<u8> {
        let Some(center) = self.map(x, y) else {
            return Rgb([0, 0, 0]);
        };
        let footprint = [self.map(x + 1.0, y), self.map(x, y + 1.0)]
            .into_iter()
            .flatten()
            .map(|next| (next.x - center.x).hypot(next.y - center.y))
            .fold(1.0, f64::max);
        let level = if footprint >= 4.0 {
            2
        } else if footprint >= 2.0 {
            1
        } else {
            0
        };
        let level = level.min(levels.len() - 1);
        let scale = f64::from(1_u32 << level);
        bilinear(
            &levels[level],
            center.x / scale - 0.5,
            center.y / scale - 0.5,
        )
    }
}

#[derive(Debug, Clone, Copy)]
struct Point {
    x: f64,
    y: f64,
}

/// `source` and its halvings, down to `LAST_LEVEL`.
fn mip_levels(source: RgbImage) -> Vec<RgbImage> {
    let mut levels = vec![source];
    while levels.len() <= LAST_LEVEL {
        let last = &levels[levels.len() - 1];
        if last.width() < 2 || last.height() < 2 {
            break;
        }
        let halved = halve(last);
        levels.push(halved);
    }
    levels
}

/// `image` at half size, each pixel the mean of a 2×2 block.
fn halve(image: &RgbImage) -> RgbImage {
    RgbImage::from_fn(image.width() / 2, image.height() / 2, |x, y| {
        let mut sum = [0_u16; 3];
        for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            let pixel = image.get_pixel(2 * x + dx, 2 * y + dy);
            for (total, channel) in sum.iter_mut().zip(pixel.0) {
                *total += u16::from(channel);
            }
        }
        Rgb(sum.map(|total| u8::try_from((total + 2) / 4).expect("a mean of bytes fits a byte")))
    })
}

/// Bilinear sample of `image` at pixel coordinates `(x, y)` (centers on
/// integers); outside the image is black.
fn bilinear(image: &RgbImage, x: f64, y: f64) -> Rgb<u8> {
    let left = x.floor();
    let top = y.floor();
    let right_weight = x - left;
    let bottom_weight = y - top;
    let mut color = [0.0_f64; 3];
    for (dx, dy, weight) in [
        (0.0, 0.0, (1.0 - right_weight) * (1.0 - bottom_weight)),
        (1.0, 0.0, right_weight * (1.0 - bottom_weight)),
        (0.0, 1.0, (1.0 - right_weight) * bottom_weight),
        (1.0, 1.0, right_weight * bottom_weight),
    ] {
        if let Some(pixel) = texel(image, left + dx, top + dy) {
            for (total, channel) in color.iter_mut().zip(pixel.0) {
                *total += weight * f64::from(channel);
            }
        }
    }
    Rgb(color.map(to_byte))
}

fn texel(image: &RgbImage, x: f64, y: f64) -> Option<&Rgb<u8>> {
    if x < 0.0 || y < 0.0 || x >= f64::from(image.width()) || y >= f64::from(image.height()) {
        return None;
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "checked against the image bounds above"
    )]
    Some(image.get_pixel(x as u32, y as u32))
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to the byte range first"
)]
fn to_byte(value: f64) -> u8 {
    value.round().clamp(0.0, 255.0) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_inverse_undoes_the_transform() {
        let perspective = Perspective::new([
            [0.324, -0.244, 42.0],
            [0.0378, 0.564, -198.1],
            [-9.09e-5, 6.85e-5, 0.988],
        ]);
        let there = perspective.map(1000.0, 700.0).expect("in front");
        let back = perspective
            .inverse()
            .map(there.x, there.y)
            .expect("in front");
        assert!((back.x - 1000.0).abs() < 1e-6, "x comes back: {back:?}");
        assert!((back.y - 700.0).abs() < 1e-6, "y comes back: {back:?}");
    }

    #[test]
    fn halving_averages_blocks() {
        let image = RgbImage::from_fn(4, 2, |x, _| {
            if x < 2 {
                Rgb([200, 0, 0])
            } else {
                Rgb([0, 0, 100])
            }
        });
        let halved = halve(&image);
        assert_eq!(halved.dimensions(), (2, 1), "half size");
        assert_eq!(halved.get_pixel(0, 0), &Rgb([200, 0, 0]), "left block");
        assert_eq!(halved.get_pixel(1, 0), &Rgb([0, 0, 100]), "right block");
    }

    #[test]
    fn identity_draws_the_source_unchanged() {
        let source = RgbImage::from_fn(8, 6, |x, y| {
            Rgb([
                u8::try_from(x * 30).expect("small"),
                u8::try_from(y * 40).expect("small"),
                7,
            ])
        });
        let identity = Perspective::new([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);
        let drawn = identity.draw(source.clone(), 8, 6);
        assert_eq!(drawn, source, "pixel for pixel");
    }
}
