//! `ImageSize` and `SizeRequest`: how big a processed image comes out
//! (Jellyfin's `DrawingUtils.Resize` and `ResizeFill`).

/// Pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageSize {
    pub width: u32,
    pub height: u32,
}

/// The size parameters of an image request (0 counts as absent).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SizeRequest {
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub max_width: Option<u32>,
    pub max_height: Option<u32>,
    pub fill_width: Option<u32>,
    pub fill_height: Option<u32>,
}

impl SizeRequest {
    /// The output size for an image of `original` size: an exact width
    /// and height (stretched), else one side with the aspect kept, then
    /// the maximums, then scaled down to just cover the fill box (never
    /// cropped). Never 0, and never more pixels than [`MAX_PIXELS`] or
    /// the original, whichever is more (shrunk with its shape kept): the
    /// sizes come from anyone asking for a picture, and the resizer holds
    /// the whole output in memory.
    #[must_use]
    pub fn target(&self, original: ImageSize) -> ImageSize {
        let resized = self.resize(original);
        let filled = fill(resized, self.fill_width, self.fill_height);
        bounded(filled, original)
    }

    /// `DrawingUtils.Resize`.
    fn resize(&self, original: ImageSize) -> ImageSize {
        let given = |value: Option<u32>| value.filter(|&value| value > 0);
        let mut size = original;
        match (given(self.width), given(self.height)) {
            (Some(width), Some(height)) => size = ImageSize { width, height },
            (None, Some(height)) => size = with_height(size, height),
            (Some(width), None) => size = with_width(size, width),
            (None, None) => {}
        }
        if let Some(max_height) = given(self.max_height).filter(|&max| max < size.height) {
            size = with_height(size, max_height);
        }
        if let Some(max_width) = given(self.max_width).filter(|&max| max < size.width) {
            size = with_width(size, max_width);
        }
        size
    }

    /// Whether the request asks for no particular size.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.width.is_none()
            && self.height.is_none()
            && self.max_width.is_none()
            && self.max_height.is_none()
    }
}

/// The most pixels an enlarged picture gets (8K UHD).
pub const MAX_PIXELS: u64 = 7680 * 4320;

/// `size` shrunk, its shape kept, to at most [`MAX_PIXELS`] or the
/// original's pixels; each side at least 1.
fn bounded(size: ImageSize, original: ImageSize) -> ImageSize {
    let pixels = |size: ImageSize| u64::from(size.width) * u64::from(size.height);
    let limit = MAX_PIXELS.max(pixels(original));
    let wanted = pixels(size);
    if wanted <= limit {
        return ImageSize {
            width: size.width.max(1),
            height: size.height.max(1),
        };
    }
    #[expect(
        clippy::cast_precision_loss,
        reason = "the scale needs no exact pixel counts"
    )]
    let scale = (limit as f64 / wanted as f64).sqrt();
    ImageSize {
        width: to_pixels((f64::from(size.width) * scale).floor()).max(1),
        height: to_pixels((f64::from(size.height) * scale).floor()).max(1),
    }
}

/// The aspect kept at a new height (`Convert.ToInt32`: halves to even).
fn with_height(size: ImageSize, height: u32) -> ImageSize {
    let width = f64::from(height) / f64::from(size.height.max(1)) * f64::from(size.width);
    ImageSize {
        width: to_pixels(width),
        height,
    }
}

fn with_width(size: ImageSize, width: u32) -> ImageSize {
    let height = f64::from(width) / f64::from(size.width.max(1)) * f64::from(size.height);
    ImageSize {
        width,
        height: to_pixels(height),
    }
}

/// `DrawingUtils.ResizeFill`: the smallest size with the same aspect that
/// covers the fill box, if that is smaller than `size`.
fn fill(size: ImageSize, fill_width: Option<u32>, fill_height: Option<u32>) -> ImageSize {
    let given = |value: Option<u32>| value.filter(|&value| value > 0);
    if given(fill_width).is_none() && given(fill_height).is_none() {
        return size;
    }
    let fill_width = f64::from(given(fill_width).unwrap_or(1));
    let fill_height = f64::from(given(fill_height).unwrap_or(1));
    let ratio = (f64::from(size.width) / fill_width).min(f64::from(size.height) / fill_height);
    if ratio < 1.0 {
        return size;
    }
    ImageSize {
        width: to_pixels((f64::from(size.width) / ratio).ceil()),
        height: to_pixels((f64::from(size.height) / ratio).ceil()),
    }
}

/// A computed side in whole pixels.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "sides are positive and far below u32::MAX"
)]
fn to_pixels(value: f64) -> u32 {
    value.round_ties_even().max(0.0) as u32
}

#[cfg(test)]
mod tests {
    use super::ImageSize;
    use super::SizeRequest;

    const POSTER: ImageSize = ImageSize {
        width: 1000,
        height: 1500,
    };

    fn size(width: u32, height: u32) -> ImageSize {
        ImageSize { width, height }
    }

    #[test]
    fn huge_requests_are_bounded() {
        let original = size(1000, 500);
        let asked = SizeRequest {
            width: Some(60_000),
            height: Some(60_000),
            ..SizeRequest::default()
        };
        let target = asked.target(original);
        let pixels = u64::from(target.width) * u64::from(target.height);
        assert!(pixels <= super::MAX_PIXELS, "{target:?}");
        assert_eq!(target.width, target.height, "the shape asked for is kept");
        let tall = SizeRequest {
            width: Some(u32::MAX),
            ..SizeRequest::default()
        };
        let target = tall.target(size(1, 1));
        assert!(target.width >= 1 && target.height >= 1, "{target:?}");
        let big = size(10_000, 10_000);
        assert_eq!(
            SizeRequest::default().target(big),
            big,
            "a large original keeps its size"
        );
    }

    #[test]
    fn resize_like_drawing_utils() {
        let request = |request: SizeRequest| request.target(POSTER);
        assert_eq!(request(SizeRequest::default()), POSTER);
        let exact = SizeRequest {
            width: Some(300),
            height: Some(300),
            ..SizeRequest::default()
        };
        assert_eq!(request(exact), size(300, 300), "stretched");
        let height = SizeRequest {
            height: Some(300),
            ..SizeRequest::default()
        };
        assert_eq!(request(height), size(200, 300));
        let width = SizeRequest {
            width: Some(333),
            ..SizeRequest::default()
        };
        assert_eq!(request(width), size(333, 500), "499.5 to even");
        let halves = SizeRequest {
            width: Some(667),
            ..SizeRequest::default()
        };
        assert_eq!(request(halves), size(667, 1000), "1000.5 to even");
        let max = SizeRequest {
            max_width: Some(400),
            max_height: Some(450),
            ..SizeRequest::default()
        };
        assert_eq!(request(max), size(300, 450));
        let bigger_max = SizeRequest {
            max_width: Some(4000),
            ..SizeRequest::default()
        };
        assert_eq!(request(bigger_max), POSTER, "never enlarged by a maximum");
        let zero = SizeRequest {
            width: Some(0),
            ..SizeRequest::default()
        };
        assert_eq!(request(zero), POSTER, "0 is absent");
        let both_then_max = SizeRequest {
            width: Some(2000),
            height: Some(1000),
            max_width: Some(500),
            ..SizeRequest::default()
        };
        assert_eq!(request(both_then_max), size(500, 250));
    }

    #[test]
    fn fill_covers_the_box_without_cropping() {
        let fill = |width: Option<u32>, height: Option<u32>| {
            SizeRequest {
                fill_width: width,
                fill_height: height,
                ..SizeRequest::default()
            }
            .target(POSTER)
        };
        assert_eq!(fill(Some(400), Some(400)), size(400, 600));
        assert_eq!(fill(Some(400), None), size(400, 600));
        assert_eq!(fill(None, Some(300)), size(200, 300));
        assert_eq!(fill(Some(3000), Some(3000)), POSTER, "never enlarged");
        assert_eq!(fill(Some(333), Some(1)), size(333, 500), "rounded up");
        assert_eq!(fill(Some(0), None), POSTER);
    }

    #[test]
    fn sides_are_at_least_one_pixel() {
        let tiny = SizeRequest {
            width: Some(1),
            ..SizeRequest::default()
        };
        assert_eq!(tiny.target(size(1000, 10)), size(1, 1));
    }
}
