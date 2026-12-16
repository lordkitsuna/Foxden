//! `ImageFacts::read` on encoded files.

use std::path::Path;

use foxden_images::ImageFacts;
use image::ExtendedColorType;
use image::ImageEncoder;
use image::RgbImage;
use image::codecs::jpeg::JpegEncoder;

/// A TIFF block with one tag: orientation 6 (rotate 90° clockwise).
const EXIF_ROTATE_90: &[u8] = &[
    b'M', b'M', 0, 42, 0, 0, 0, 8, 0, 1, 0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, 6, 0, 0, 0, 0, 0, 0,
];

fn gradient(width: u32, height: u32) -> RgbImage {
    RgbImage::from_fn(width, height, |x, y| {
        image::Rgb([
            u8::try_from(x * 255 / width).expect("byte"),
            u8::try_from(y * 255 / height).expect("byte"),
            128,
        ])
    })
}

fn jpeg(path: &Path, image: &RgbImage, exif: &[u8]) {
    let file = std::fs::File::create(path).expect("creates");
    let mut encoder = JpegEncoder::new_with_quality(file, 90);
    encoder
        .set_exif_metadata(exif.to_vec())
        .expect("exif supported");
    encoder
        .write_image(
            image.as_raw(),
            image.width(),
            image.height(),
            ExtendedColorType::Rgb8,
        )
        .expect("encodes");
}

#[test]
fn sizes_and_hashes_come_from_the_content() {
    let dir = tempfile::tempdir().expect("temp dir");
    // Named .jpg but a PNG: the content decides.
    let png = dir.path().join("poster.jpg");
    gradient(300, 200)
        .save_with_format(&png, image::ImageFormat::Png)
        .expect("png");
    let facts = ImageFacts::read(&png).expect("reads");
    assert_eq!((facts.width, facts.height), (300, 200));
    // 5 x 4 components: (5 - 1) + (4 - 1) * 9 = 31, base 83 "V".
    assert!(facts.blurhash.starts_with('V'), "{}", facts.blurhash);
    assert_eq!(facts.blurhash.len(), 4 + 2 * 5 * 4, "{}", facts.blurhash);
    let small = dir.path().join("small.png");
    gradient(40, 40).save(&small).expect("png");
    let facts = ImageFacts::read(&small).expect("reads");
    // Square: sqrt(16) + 1 = 5 x 5 components (Jellyfin's rounding):
    // 4 + 4 * 9 = 40, "e".
    assert!(facts.blurhash.starts_with('e'), "{}", facts.blurhash);
}

#[test]
fn the_exif_orientation_is_applied() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("rotated.jpg");
    jpeg(&path, &gradient(200, 100), EXIF_ROTATE_90);
    let facts = ImageFacts::read(&path).expect("reads");
    assert_eq!((facts.width, facts.height), (100, 200), "shown upright");
    let plain = dir.path().join("plain.jpg");
    jpeg(&plain, &gradient(200, 100), &[]);
    let facts = ImageFacts::read(&plain).expect("reads");
    assert_eq!((facts.width, facts.height), (200, 100));
}

#[test]
fn unreadable_files_fail() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("broken.jpg");
    std::fs::write(&path, b"not an image").expect("writes");
    assert!(ImageFacts::read(&path).is_err());
    assert!(ImageFacts::read(&dir.path().join("missing.jpg")).is_err());
}
