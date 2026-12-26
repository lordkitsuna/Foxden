//! `ImageProcessor`: resized and re-encoded item images, cached on disk
//! (Jellyfin's `ImageProcessor.ProcessImage` and `SkiaEncoder.EncodeImage`).
//!
//! The original file is sent when nothing needs changing, for GIFs
//! (animation would be lost), and when processing fails. Otherwise the
//! image is decoded (EXIF orientation applied for every image, where
//! Jellyfin does it for photos only), resized with Lanczos3, overlaid
//! (`Overlays`) and encoded (a JPEG at its own size becomes JPEG XL
//! losslessly, ADR 0008);
//! the file goes to `<images>/resized-images/<c>/<md5>.<ext>`, named by
//! the request (`ProcessingOptions::cache_name`), and is reused until the
//! original's date changes; the folder is kept within a `CacheBudget`.
//! Callers run it on a blocking thread and limit how many run at once.

use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;

use fast_image_resize::PixelType;
use fast_image_resize::Resizer;
use fast_image_resize::images::Image;
use image::DynamicImage;
use image::ExtendedColorType;
use image::ImageDecoder;
use image::ImageEncoder;
use image::ImageReader;
use image::RgbImage;
use image::RgbaImage;
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use thiserror::Error;

use crate::CacheBudget;
use crate::ImageReadError;
use crate::ImageSize;
use crate::JxlPixels;
use crate::OutputFormat;
use crate::Overlays;
use crate::ProcessingOptions;
use crate::overlay::ColorError;
use crate::webp_encoder;
use crate::webp_encoder::WebpPixels;

/// What to send for a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProcessedImage {
    /// The original file, as it is.
    Original,
    /// A processed file in the cache.
    Encoded { path: PathBuf, format: OutputFormat },
}

/// `ImageProcessor::lookup`'s answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lookup {
    /// What to send, with no work.
    Found(ProcessedImage),
    /// The cache file an encode to `format` would write.
    Missing { path: PathBuf, format: OutputFormat },
}

/// The original image of a request.
#[derive(Debug, Clone, Copy)]
pub struct OriginalImage<'a> {
    pub path: &'a Path,
    /// Its write time in .NET ticks (part of the cache name).
    pub date_ticks: i64,
    /// Its size, when known.
    pub size: Option<ImageSize>,
}

/// Why an image could not be processed.
#[derive(Debug, Error)]
pub enum ProcessError {
    #[error(transparent)]
    Read(#[from] ImageReadError),
    #[error("cannot resize the image")]
    Resize,
    #[error("cannot encode the image")]
    Encode,
    #[error(transparent)]
    Color(#[from] ColorError),
    #[error("cannot write the cached image")]
    Write(#[source] std::io::Error),
}

/// The processed-image cache's default size limit.
pub const DEFAULT_CACHE_BYTES: u64 = 4 * 1024 * 1024 * 1024;

/// Processes images into a cache folder.
#[derive(Debug, Clone)]
pub struct ImageProcessor {
    folder: PathBuf,
    /// Shared by the clones (each request processes on its own thread).
    budget: Arc<CacheBudget>,
}

impl ImageProcessor {
    /// Caches under `images_folder` (Jellyfin's image cache path,
    /// `<cache>/images`), within [`DEFAULT_CACHE_BYTES`].
    #[must_use]
    pub fn new(images_folder: &Path) -> Self {
        Self::with_cache_limit(images_folder, DEFAULT_CACHE_BYTES)
    }

    /// Caches under `images_folder` within `max_bytes`.
    #[must_use]
    pub fn with_cache_limit(images_folder: &Path, max_bytes: u64) -> Self {
        let folder = images_folder.join("resized-images");
        Self {
            budget: Arc::new(CacheBudget::new(&folder, max_bytes)),
            folder,
        }
    }

    /// What `process` would send without encoding anything: the
    /// original, or the cached file; else the cache file an encode would
    /// write.
    #[must_use]
    pub fn lookup(&self, original: OriginalImage<'_>, options: &ProcessingOptions) -> Lookup {
        let is_gif = original
            .path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("gif"));
        if is_gif || options.keeps_original(original.path, original.size) {
            return Lookup::Found(ProcessedImage::Original);
        }
        let format = OutputFormat::choose(&options.formats, original.path);
        let name = options.cache_name(original.path, original.date_ticks, format);
        let path = self.cache_path(&name, format);
        if path.exists() {
            CacheBudget::read(&path);
            return Lookup::Found(ProcessedImage::Encoded { path, format });
        }
        Lookup::Missing { path, format }
    }

    /// The file to send for `original` with `options`, encoded into the
    /// cache when it is not there.
    #[must_use]
    pub fn process(
        &self,
        original: OriginalImage<'_>,
        options: &ProcessingOptions,
    ) -> ProcessedImage {
        let (path, format) = match self.lookup(original, options) {
            Lookup::Found(processed) => return processed,
            Lookup::Missing { path, format } => (path, format),
        };
        match encode(original.path, options, format) {
            Ok(None) => ProcessedImage::Original,
            Ok(Some(bytes)) => match write(&path, &bytes) {
                Ok(()) => {
                    let size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
                    self.budget.added(&path, size);
                    ProcessedImage::Encoded { path, format }
                }
                Err(error) => {
                    tracing::warn!(file = %path.display(), %error, "cannot cache an image");
                    ProcessedImage::Original
                }
            },
            Err(error) => {
                tracing::warn!(file = %original.path.display(), %error, "cannot process an image");
                ProcessedImage::Original
            }
        }
    }

    /// `GetCachePath`: the MD5 of the name, below its first character.
    fn cache_path(&self, name: &str, format: OutputFormat) -> PathBuf {
        let hash = foxden_core::md5_guid(name).simple().to_string();
        let file = format!("{hash}.{}", format.extension());
        self.folder.join(&hash[..1]).join(file)
    }
}

/// The encoded image, or `None` when the decoded image needs no change.
///
/// # Errors
/// Decoding, resizing or encoding fails.
pub fn encode(
    path: &Path,
    options: &ProcessingOptions,
    format: OutputFormat,
) -> Result<Option<Vec<u8>>, ProcessError> {
    let image = decode(path)?;
    let size = ImageSize {
        width: image.width(),
        height: image.height(),
    };
    if options.keeps_original(path, Some(size)) {
        return Ok(None);
    }
    let target = options.size.target(size);
    if format == OutputFormat::Jxl
        && target == size
        && options.overlays.is_empty()
        && let Some(jxl) = recompress_jpeg(path)
    {
        return Ok(Some(jxl));
    }
    let mut resized = resize(image, target)?;
    if !options.overlays.is_empty() {
        resized = draw_overlays(resized, &options.overlays)?;
    }
    encode_pixels(&resized, format, options.quality).map(Some)
}

/// A JPEG served at its own size, recompressed losslessly into JPEG XL;
/// `None` for other files and JPEGs the backend cannot carry over (those
/// are encoded from pixels).
fn recompress_jpeg(path: &Path) -> Option<Vec<u8>> {
    let encoder = crate::jxl_encoder()?;
    let bytes = std::fs::read(path).ok()?;
    if !bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return None;
    }
    encoder.recompress_jpeg(&bytes).ok()
}

/// The largest image side decoded, in pixels.
pub(crate) const MAX_SIDE: u32 = 16_384;
/// The most memory a decoder may take: a 64-megapixel image in RGBA.
/// `image`'s default is 512 MiB, and pixels in another layout are
/// converted for resizing: an image in a media folder could ask for
/// gigabytes.
pub(crate) const MAX_DECODE_BYTES: u64 = 256 * 1024 * 1024;

/// Decodes the image at `path` (format from its content), turned as its
/// orientation says, within [`MAX_SIDE`] and [`MAX_DECODE_BYTES`].
pub(crate) fn decode(path: &Path) -> Result<DynamicImage, ImageReadError> {
    let mut reader = ImageReader::open(path)?.with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    reader.limits(limits);
    let mut decoder = reader.into_decoder()?;
    // `max_alloc` bounds the decoders' own buffers, not the image's,
    // which `from_decoder` allocates at the size the header claims.
    if decoder.total_bytes() > MAX_DECODE_BYTES {
        return Err(ImageReadError::Image(image::ImageError::Limits(
            image::error::LimitError::from_kind(image::error::LimitErrorKind::InsufficientMemory),
        )));
    }
    let orientation = decoder.orientation()?;
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    Ok(image)
}

/// Pixels after resizing: RGB, or RGBA when the image has alpha.
#[derive(Debug)]
pub struct Pixels {
    pub size: ImageSize,
    pub has_alpha: bool,
    pub data: Vec<u8>,
}

/// `image` scaled to `target`. Taken by value: an image decoded as RGB8
/// or RGBA8 (most JPEGs and PNGs) is resized from its own pixels, not a
/// copy of them (18 to 25 MB for large fanart).
pub(crate) fn resize(image: DynamicImage, target: ImageSize) -> Result<Pixels, ProcessError> {
    let has_alpha = image.color().has_alpha();
    let (width, height) = (image.width(), image.height());
    let (data, pixel_type) = if has_alpha {
        (image.into_rgba8().into_raw(), PixelType::U8x4)
    } else {
        (image.into_rgb8().into_raw(), PixelType::U8x3)
    };
    let source =
        Image::from_vec_u8(width, height, data, pixel_type).map_err(|_| ProcessError::Resize)?;
    let mut resized = Image::new(target.width, target.height, pixel_type);
    Resizer::new()
        .resize(&source, &mut resized, None)
        .map_err(|_| ProcessError::Resize)?;
    Ok(Pixels {
        size: target,
        has_alpha,
        data: resized.into_vec(),
    })
}

/// Encodes `pixels` (JPEG drops the alpha channel).
///
/// # Errors
/// The encoder fails.
pub fn encode_pixels(
    pixels: &Pixels,
    format: OutputFormat,
    quality: u8,
) -> Result<Vec<u8>, ProcessError> {
    let ImageSize { width, height } = pixels.size;
    let color = if pixels.has_alpha {
        ExtendedColorType::Rgba8
    } else {
        ExtendedColorType::Rgb8
    };
    let mut bytes = Vec::new();
    match format {
        OutputFormat::Jpeg => {
            let rgb;
            let data = if pixels.has_alpha {
                rgb = drop_alpha(&pixels.data);
                &rgb
            } else {
                &pixels.data
            };
            JpegEncoder::new_with_quality(&mut bytes, quality.clamp(1, 100))
                .write_image(data, width, height, ExtendedColorType::Rgb8)
                .map_err(|_| ProcessError::Encode)?;
        }
        OutputFormat::Png => PngEncoder::new(&mut bytes)
            .write_image(&pixels.data, width, height, color)
            .map_err(|_| ProcessError::Encode)?,
        OutputFormat::Webp => {
            let data = if pixels.has_alpha {
                WebpPixels::Rgba(&pixels.data)
            } else {
                WebpPixels::Rgb(&pixels.data)
            };
            bytes = webp_encoder::encode_webp(data, width, height, quality)
                .map_err(|_| ProcessError::Encode)?;
        }
        OutputFormat::Jxl => {
            let encoder = crate::jxl_encoder().ok_or(ProcessError::Encode)?;
            let pixels = JxlPixels {
                data: &pixels.data,
                width,
                height,
                has_alpha: pixels.has_alpha,
            };
            bytes = encoder
                .encode_pixels(pixels, quality)
                .map_err(|_| ProcessError::Encode)?;
        }
    }
    Ok(bytes)
}

/// The resized pixels with the overlays drawn (RGBA, alpha kept only
/// where something stays transparent).
fn draw_overlays(pixels: Pixels, overlays: &Overlays) -> Result<Pixels, ProcessError> {
    let ImageSize { width, height } = pixels.size;
    let rgba = if pixels.has_alpha {
        RgbaImage::from_raw(width, height, pixels.data)
    } else {
        RgbImage::from_raw(width, height, pixels.data)
            .map(|rgb| DynamicImage::ImageRgb8(rgb).to_rgba8())
    }
    .ok_or(ProcessError::Resize)?;
    let drawn = overlays.draw(&rgba)?;
    let has_alpha = drawn.pixels().any(|pixel| pixel[3] < 255);
    let data = if has_alpha {
        drawn.into_raw()
    } else {
        drop_alpha(drawn.as_raw())
    };
    Ok(Pixels {
        size: pixels.size,
        has_alpha,
        data,
    })
}

fn drop_alpha(rgba: &[u8]) -> Vec<u8> {
    let mut rgb = Vec::with_capacity(rgba.len() / 4 * 3);
    for [red, green, blue, _] in rgba.as_chunks::<4>().0 {
        rgb.extend_from_slice(&[*red, *green, *blue]);
    }
    rgb
}

/// Writes through a temporary file, so readers never see half an image.
fn write(path: &Path, bytes: &[u8]) -> Result<(), ProcessError> {
    let folder = path.parent().expect("cache files are in a folder");
    std::fs::create_dir_all(folder).map_err(ProcessError::Write)?;
    let temporary = foxden_core::temporary_file::beside(path);
    std::fs::write(&temporary, bytes).map_err(ProcessError::Write)?;
    std::fs::rename(&temporary, path).map_err(ProcessError::Write)
}
