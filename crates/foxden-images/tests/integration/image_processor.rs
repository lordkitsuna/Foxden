//! `ImageProcessor::process` on real files.

use std::path::Path;
use std::path::PathBuf;

use foxden_images::ImageProcessor;
use foxden_images::ImageSize;
use foxden_images::Lookup;
use foxden_images::OriginalImage;
use foxden_images::OutputFormat;
use foxden_images::Overlays;
use foxden_images::ProcessedImage;
use foxden_images::ProcessingOptions;
use foxden_images::SizeRequest;
use image::RgbImage;
use image::RgbaImage;
use tempfile::TempDir;

struct Setup {
    dir: TempDir,
    processor: ImageProcessor,
}

impl Setup {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let processor = ImageProcessor::new(&dir.path().join("cache/images"));
        Self { dir, processor }
    }

    fn file(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn process(&self, path: &Path, options: &ProcessingOptions) -> ProcessedImage {
        self.processor.process(
            OriginalImage {
                path,
                date_ticks: 1,
                size: None,
            },
            options,
        )
    }
}

fn poster(path: &Path) {
    RgbImage::from_fn(1000, 1500, |x, y| {
        image::Rgb([
            u8::try_from(x % 256).expect("byte"),
            u8::try_from(y % 256).expect("byte"),
            60,
        ])
    })
    .save(path)
    .expect("poster");
}

fn options(max_width: Option<u32>, quality: u8, formats: &[OutputFormat]) -> ProcessingOptions {
    ProcessingOptions {
        size: SizeRequest {
            max_width,
            ..SizeRequest::default()
        },
        quality,
        formats: formats.to_vec(),
        overlays: Overlays::default(),
    }
}

fn encoded(found: ProcessedImage) -> (PathBuf, OutputFormat) {
    match found {
        ProcessedImage::Encoded { path, format } => (path, format),
        ProcessedImage::Original => panic!("expected a processed image"),
    }
}

fn size_of(path: &Path) -> ImageSize {
    let image = image::open(path).expect("decodes");
    ImageSize {
        width: image.width(),
        height: image.height(),
    }
}

#[test]
fn plain_requests_get_the_original() {
    let setup = Setup::new();
    let jpg = setup.file("poster.jpg");
    poster(&jpg);
    let plain = options(None, 90, &[OutputFormat::Jpeg]);
    assert_eq!(setup.process(&jpg, &plain), ProcessedImage::Original);
    let within = options(Some(1000), 96, &[OutputFormat::Jpeg]);
    assert_eq!(
        setup.process(&jpg, &within),
        ProcessedImage::Original,
        "already small enough (found on decoding)"
    );
    assert!(!setup.dir.path().join("cache").exists(), "nothing cached");
}

#[test]
fn resized_images_are_encoded_and_cached() {
    let setup = Setup::new();
    let jpg = setup.file("poster.jpg");
    poster(&jpg);
    let all = [OutputFormat::Jpeg, OutputFormat::Png, OutputFormat::Webp];
    let (path, format) = encoded(setup.process(&jpg, &options(Some(300), 90, &all)));
    assert_eq!(format, OutputFormat::Webp);
    assert!(
        path.starts_with(setup.dir.path().join("cache/images/resized-images")),
        "{}",
        path.display()
    );
    assert_eq!(path.extension().and_then(|e| e.to_str()), Some("webp"));
    assert_eq!(
        size_of(&path),
        ImageSize {
            width: 300,
            height: 450
        }
    );
    std::fs::write(&path, b"cached").expect("marks");
    let (again, _) = encoded(setup.process(&jpg, &options(Some(300), 90, &all)));
    assert_eq!(again, path);
    assert_eq!(std::fs::read(&again).expect("reads"), b"cached", "reused");
    let later = setup.processor.process(
        OriginalImage {
            path: &jpg,
            date_ticks: 2,
            size: None,
        },
        &options(Some(300), 90, &all),
    );
    assert_ne!(encoded(later).0, path, "a changed original gets a new file");
    let jpeg_only = encoded(setup.process(&jpg, &options(None, 50, &[OutputFormat::Jpeg])));
    assert_eq!(jpeg_only.1, OutputFormat::Jpeg, "low quality re-encodes");
    assert_eq!(
        size_of(&jpeg_only.0),
        ImageSize {
            width: 1000,
            height: 1500
        }
    );
}

#[test]
fn transparency_is_kept() {
    let setup = Setup::new();
    let logo = setup.file("logo.png");
    RgbaImage::from_fn(400, 100, |x, _| {
        image::Rgba([255, 0, 0, u8::try_from(x % 256).expect("byte")])
    })
    .save(&logo)
    .expect("logo");
    let classic = [OutputFormat::Jpeg, OutputFormat::Png];
    let (path, format) = encoded(setup.process(&logo, &options(Some(200), 90, &classic)));
    assert_eq!(format, OutputFormat::Png);
    let decoded = image::open(&path).expect("decodes");
    assert!(decoded.color().has_alpha());
    let (webp, _) = encoded(setup.process(&logo, &options(Some(200), 90, &[OutputFormat::Webp])));
    assert!(
        image::open(&webp).expect("decodes").color().has_alpha(),
        "WebP too"
    );
    let (jpeg, format) =
        encoded(setup.process(&logo, &options(Some(200), 90, &[OutputFormat::Jpeg])));
    assert_eq!(format, OutputFormat::Jpeg);
    assert_eq!(
        size_of(&jpeg),
        ImageSize {
            width: 200,
            height: 50
        }
    );
}

#[test]
fn gifs_and_broken_files_stay_original() {
    let setup = Setup::new();
    let gif = setup.file("anim.gif");
    RgbImage::new(50, 50).save(&gif).expect("gif");
    let small = options(Some(10), 90, &[OutputFormat::Jpeg]);
    assert_eq!(setup.process(&gif, &small), ProcessedImage::Original);
    let broken = setup.file("broken.jpg");
    std::fs::write(&broken, b"not an image").expect("writes");
    assert_eq!(setup.process(&broken, &small), ProcessedImage::Original);
}

#[test]
fn overlays_are_drawn_even_at_full_size() {
    let setup = Setup::new();
    let jpg = setup.file("poster.jpg");
    poster(&jpg);
    let request = ProcessingOptions {
        overlays: Overlays {
            percent_played: 50.0,
            ..Overlays::default()
        },
        ..options(None, 90, &[OutputFormat::Png])
    };
    let (path, format) = encoded(setup.process(&jpg, &request));
    assert_eq!(format, OutputFormat::Png);
    let drawn = image::open(&path).expect("decodes").to_rgba8();
    assert_eq!(drawn.dimensions(), (1000, 1500));
    assert_eq!(
        drawn.get_pixel(10, 1495).0,
        [0x00, 0xA4, 0xDC, 0xFF],
        "the bar"
    );
    assert!(
        !image::open(&path).expect("decodes").color().has_alpha(),
        "opaque"
    );
    let bad = ProcessingOptions {
        overlays: Overlays {
            background_color: Some("nope".to_owned()),
            ..Overlays::default()
        },
        ..options(None, 90, &[OutputFormat::Png])
    };
    assert_eq!(
        setup.process(&jpg, &bad),
        ProcessedImage::Original,
        "as Jellyfin on errors"
    );
}

/// JPEG XL's codestream or container signature.
fn is_jxl(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0xFF, 0x0A]) || bytes.starts_with(b"\0\0\0\x0cJXL \r\n\x87\n")
}

#[cfg(any(feature = "jxl-libjxl", feature = "jxl-rust"))]
#[test]
fn jpeg_xl_for_clients_that_take_it() {
    let setup = Setup::new();
    let jpg = setup.file("poster.jpg");
    poster(&jpg);
    let takes_jxl = [OutputFormat::Jxl, OutputFormat::Webp, OutputFormat::Jpeg];
    let (path, format) = encoded(setup.process(&jpg, &options(None, 90, &takes_jxl)));
    assert_eq!(format, OutputFormat::Jxl, "even at its own size");
    let jxl = std::fs::read(&path).expect("reads");
    assert!(is_jxl(&jxl));
    let has_reconstruction = jxl.windows(4).any(|window| window == b"jbrd");
    assert!(has_reconstruction, "a JPEG is recompressed losslessly");
    #[cfg(feature = "jxl-libjxl")]
    {
        let decoder = jpegxl_rs::decoder_builder().build().expect("decoder");
        let (_, rebuilt) = decoder.reconstruct(&jxl).expect("reconstructs");
        let jpegxl_rs::decode::Data::Jpeg(rebuilt) = rebuilt else {
            panic!("no JPEG inside");
        };
        assert_eq!(rebuilt, std::fs::read(&jpg).expect("reads"), "bit for bit");
    }
    let (resized, _) = encoded(setup.process(&jpg, &options(Some(300), 90, &takes_jxl)));
    let resized = std::fs::read(resized).expect("reads");
    assert!(is_jxl(&resized));
    assert!(
        !resized.windows(4).any(|window| window == b"jbrd"),
        "resized from pixels"
    );
    let png = setup.file("logo.png");
    RgbaImage::from_pixel(64, 32, image::Rgba([10, 20, 30, 128]))
        .save(&png)
        .expect("png");
    let (logo, format) = encoded(setup.process(&png, &options(None, 90, &takes_jxl)));
    assert_eq!(format, OutputFormat::Jxl);
    assert!(is_jxl(&std::fs::read(logo).expect("reads")));
}

#[cfg(not(any(feature = "jxl-libjxl", feature = "jxl-rust")))]
#[test]
fn without_a_backend_jpeg_xl_is_never_sent() {
    let setup = Setup::new();
    let jpg = setup.file("poster.jpg");
    poster(&jpg);
    let takes_jxl = [OutputFormat::Jxl, OutputFormat::Jpeg];
    assert_eq!(
        setup.process(&jpg, &options(None, 90, &takes_jxl)),
        ProcessedImage::Original
    );
    let (path, format) = encoded(setup.process(&jpg, &options(Some(300), 90, &takes_jxl)));
    assert_eq!(format, OutputFormat::Jpeg);
    assert!(!is_jxl(&std::fs::read(path).expect("reads")));
}

/// The cache folder's bytes.
fn cache_bytes(folder: &Path) -> u64 {
    let mut total = 0;
    for entry in std::fs::read_dir(folder).expect("cache folder").flatten() {
        for file in std::fs::read_dir(entry.path())
            .expect("subfolder")
            .flatten()
        {
            total += file.metadata().expect("metadata").len();
        }
    }
    total
}

/// Many sizes of one picture stay within the cache's limit: the least
/// recently used go, the newest stays.
#[test]
fn the_cache_keeps_within_its_limit() {
    let dir = tempfile::tempdir().expect("temp dir");
    let images = dir.path().join("cache/images");
    let limit = 200_000;
    let processor = ImageProcessor::with_cache_limit(&images, limit);
    let source = dir.path().join("poster.png");
    poster(&source);
    let mut last = None;
    for width in (100..=400).step_by(20) {
        let found = processor.process(
            OriginalImage {
                path: &source,
                date_ticks: 1,
                size: None,
            },
            &options(Some(width), 90, &[OutputFormat::Jpeg]),
        );
        last = Some(encoded(found).0);
    }
    let folder = images.join("resized-images");
    let used = cache_bytes(&folder);
    assert!(used <= limit, "{used} bytes kept, limit {limit}");
    assert!(last.expect("processed").exists(), "the newest file stays");
}

#[test]
fn lookup_finds_what_process_would_send_without_encoding() {
    let setup = Setup::new();
    let jpg = setup.file("poster.jpg");
    poster(&jpg);
    let wanted = options(Some(300), 90, &[OutputFormat::Webp]);
    let original = OriginalImage {
        path: &jpg,
        date_ticks: 1,
        size: None,
    };
    let Lookup::Missing { path, format } = setup.processor.lookup(original, &wanted) else {
        panic!("nothing cached yet");
    };
    assert!(!path.exists(), "nothing encoded");
    assert_eq!(format, OutputFormat::Webp);
    assert_eq!(
        encoded(setup.process(&jpg, &wanted)).0,
        path,
        "where process writes"
    );
    assert_eq!(
        setup.processor.lookup(original, &wanted),
        Lookup::Found(ProcessedImage::Encoded { path, format })
    );
    let as_is = options(None, 100, &[OutputFormat::Jpeg]);
    assert_eq!(
        setup.processor.lookup(original, &as_is),
        Lookup::Found(ProcessedImage::Original),
        "the original fits"
    );
}
