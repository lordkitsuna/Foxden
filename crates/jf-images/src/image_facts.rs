//! `ImageFacts`: an image file's size and BlurHash, as Jellyfin's
//! `ImageProcessor` stores them for item images.

use std::path::Path;

use image::DynamicImage;
use image::ImageDecoder;
use image::ImageReader;
use thiserror::Error;

use crate::blurhash;
use crate::blurhash::RgbPixels;

/// The largest side of the sample the hash is computed from (Jellyfin:
/// "any larger than 128x128 is too slow and there's no visually
/// discernible difference").
const SAMPLE_SIZE: u32 = 128;

/// What Jellyfin keeps about an item image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageFacts {
    /// Pixels as shown (after the EXIF orientation).
    pub width: u32,
    pub height: u32,
    pub blurhash: String,
}

/// Why an image could not be read.
#[derive(Debug, Error)]
pub enum ImageReadError {
    #[error("cannot open the image")]
    Io(#[from] std::io::Error),
    #[error("cannot decode the image")]
    Image(#[from] image::ImageError),
}

impl ImageFacts {
    /// Decodes the image at `path` (format from its content).
    ///
    /// # Errors
    /// The file cannot be read or decoded.
    pub fn read(path: &Path) -> Result<Self, ImageReadError> {
        let mut decoder = ImageReader::open(path)?
            .with_guessed_format()?
            .into_decoder()?;
        let orientation = decoder.orientation()?;
        let mut image = DynamicImage::from_decoder(decoder)?;
        image.apply_orientation(orientation);
        Ok(Self::from_image(&image))
    }

    /// The facts of a decoded image.
    #[must_use]
    pub fn from_image(image: &DynamicImage) -> Self {
        let (width, height) = (image.width(), image.height());
        let sample = if width > SAMPLE_SIZE || height > SAMPLE_SIZE {
            image.thumbnail(SAMPLE_SIZE, SAMPLE_SIZE).to_rgb8()
        } else {
            image.to_rgb8()
        };
        let (x_components, y_components) = components(width, height);
        let blurhash = blurhash::encode(
            x_components,
            y_components,
            RgbPixels {
                width: sample.width() as usize,
                height: sample.height() as usize,
                data: sample.as_raw(),
            },
        );
        Self {
            width,
            height,
            blurhash,
        }
    }
}

/// `ImageProcessor.GetImageBlurHash`: tiles close to square, mostly at
/// most 16, each count at most 9.
fn components(width: u32, height: u32) -> (usize, usize) {
    let (width, height) = (width.max(1) as f32, height.max(1) as f32);
    let x = (16.0 * width / height).sqrt();
    let y = x * height / width;
    ((x as usize + 1).min(9), (y as usize + 1).min(9))
}
