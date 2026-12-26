//! `ImageFacts`: an image file's size and BlurHash, as Jellyfin's
//! `ImageProcessor` stores them for item images.
//!
//! The hash is computed from a sample of at most 128 by 128. A JPEG large
//! enough is decoded at a reduced size straight from its DCT blocks (an
//! eighth, a quarter or a half: the smallest that still covers the
//! sample), its size read from its header, so a 4K backdrop is not
//! decoded whole for a 128-pixel sample; other formats, and JPEGs the
//! reduced decoder does not take (lossless, arithmetic-coded), are
//! decoded whole.

use std::fs::File;
use std::path::Path;

use image::DynamicImage;
use image::RgbImage;
use image::metadata::Orientation;
use thiserror::Error;
use zune_jpeg::JpegDecoder;
use zune_jpeg::JpegScale;
use zune_jpeg::zune_core::bytestream::ZCursor;
use zune_jpeg::zune_core::colorspace::ColorSpace;
use zune_jpeg::zune_core::options::DecoderOptions;

use crate::blurhash;
use crate::blurhash::RgbPixels;
use crate::image_processor;

/// The largest side of the sample the hash is computed from (Jellyfin:
/// "any larger than 128x128 is too slow and there's no visually
/// discernible difference").
const SAMPLE_SIZE: u32 = 128;

/// The reduced JPEG sizes tried, smallest first.
const JPEG_SCALES: [JpegScale; 3] = [JpegScale::Eighth, JpegScale::Quarter, JpegScale::Half];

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
    /// Reads the image at `path` (format from its content).
    ///
    /// # Errors
    /// The file cannot be read or decoded.
    pub fn read(path: &Path) -> Result<Self, ImageReadError> {
        if let Some(bytes) = jpeg_bytes(path)?
            && let Some(facts) = Self::from_reduced_jpeg(&bytes)
        {
            return Ok(facts);
        }
        Ok(Self::from_image(&image_processor::decode(path)?))
    }

    /// The facts of a decoded image.
    #[must_use]
    pub fn from_image(image: &DynamicImage) -> Self {
        Self::from_sample(image.width(), image.height(), image)
    }

    /// The facts of a JPEG decoded at a reduced size; none when it is too
    /// small to gain from it, too large for the decoding limits, or the
    /// reduced decoder does not take it (the whole decode then decides).
    fn from_reduced_jpeg(bytes: &[u8]) -> Option<Self> {
        let options = DecoderOptions::default()
            .set_strict_mode(false)
            .set_max_width(image_processor::MAX_SIDE as usize)
            .set_max_height(image_processor::MAX_SIDE as usize)
            .jpeg_set_out_colorspace(ColorSpace::RGB);
        let mut decoder = JpegDecoder::new_with_options(ZCursor::new(bytes), options);
        decoder.decode_headers().ok()?;
        let (coded_width, coded_height) = decoder.dimensions()?;
        let coded_width = u32::try_from(coded_width).ok()?;
        let coded_height = u32::try_from(coded_height).ok()?;
        // As the whole decode would: an image past the memory limit is
        // refused there, with its error.
        if u64::from(coded_width) * u64::from(coded_height) * 3 > image_processor::MAX_DECODE_BYTES
        {
            return None;
        }
        let longest = coded_width.max(coded_height) as usize;
        let scale = JPEG_SCALES.into_iter().find(|scale| {
            (longest * scale.numerator()).div_ceil(scale.denominator()) >= SAMPLE_SIZE as usize
        })?;
        let orientation = decoder
            .exif()
            .and_then(|exif| Orientation::from_exif_chunk(exif))
            .unwrap_or(Orientation::NoTransforms);
        let (reduced_width, reduced_height) = decoder.scaled_dimensions(scale)?;
        let mut pixels = vec![0; decoder.scaled_output_buffer_size(scale)?];
        decoder.decode_scaled_into(scale, &mut pixels).ok()?;
        let reduced = RgbImage::from_raw(
            u32::try_from(reduced_width).ok()?,
            u32::try_from(reduced_height).ok()?,
            pixels,
        )?;
        let mut sample = DynamicImage::ImageRgb8(reduced);
        sample.apply_orientation(orientation);
        let turned = matches!(
            orientation,
            Orientation::Rotate90
                | Orientation::Rotate270
                | Orientation::Rotate90FlipH
                | Orientation::Rotate270FlipH
        );
        let (width, height) = if turned {
            (coded_height, coded_width)
        } else {
            (coded_width, coded_height)
        };
        Some(Self::from_sample(width, height, &sample))
    }

    /// The facts of an image shown at `width` by `height`, its hash from
    /// `sample` (the image itself or a reduced decode of it).
    fn from_sample(width: u32, height: u32, sample: &DynamicImage) -> Self {
        let pixels = if sample.width() > SAMPLE_SIZE || sample.height() > SAMPLE_SIZE {
            sample.thumbnail(SAMPLE_SIZE, SAMPLE_SIZE).to_rgb8()
        } else {
            sample.to_rgb8()
        };
        let (x_components, y_components) = components(width, height);
        let blurhash = blurhash::encode(
            x_components,
            y_components,
            RgbPixels {
                width: pixels.width() as usize,
                height: pixels.height() as usize,
                data: pixels.as_raw(),
            },
        );
        Self {
            width,
            height,
            blurhash,
        }
    }
}

/// The file's bytes when it is a JPEG (by content), else none.
fn jpeg_bytes(path: &Path) -> Result<Option<Vec<u8>>, ImageReadError> {
    use std::io::Read;

    let mut file = File::open(path)?;
    let mut magic = [0_u8; 3];
    if file.read_exact(&mut magic).is_err() || magic != [0xFF, 0xD8, 0xFF] {
        return Ok(None);
    }
    let mut bytes = magic.to_vec();
    file.read_to_end(&mut bytes)?;
    Ok(Some(bytes))
}

/// `ImageProcessor.GetImageBlurHash`: tiles close to square, mostly at
/// most 16, each count at most 9.
fn components(width: u32, height: u32) -> (usize, usize) {
    let (width, height) = (width.max(1) as f32, height.max(1) as f32);
    let x = (16.0 * width / height).sqrt();
    let y = x * height / width;
    ((x as usize + 1).min(9), (y as usize + 1).min(9))
}
