//! `ImageFacts::read` on encoded files.

use std::path::Path;

use foxden_images::ImageFacts;
use image::DynamicImage;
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

/// The average colour a BlurHash carries (its DC term, characters 2 to 5
/// in base 83).
fn average_colour(blurhash: &str) -> [i32; 3] {
    const DIGITS: &str =
        "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz#$%*+,-.:;=?@[]^_{|}~";
    let mut value = 0_i32;
    for character in blurhash[2..6].chars() {
        let digit = DIGITS.find(character).expect("a base 83 digit");
        value = value * 83 + i32::try_from(digit).expect("small");
    }
    [value >> 16, (value >> 8) & 0xFF, value & 0xFF]
}

/// Two hashes of one picture: the same components and nearly the same
/// average colour.
fn assert_close(found: &str, expected: &str) {
    assert_eq!(found.len(), expected.len(), "{found} / {expected}");
    assert_eq!(
        found[..1],
        expected[..1],
        "components: {found} / {expected}"
    );
    let (found_colour, expected_colour) = (average_colour(found), average_colour(expected));
    for (left, right) in found_colour.iter().zip(expected_colour) {
        assert!(
            (left - right).abs() <= 6,
            "average colour {found_colour:?} / {expected_colour:?}"
        );
    }
}

/// A large JPEG is hashed from a reduced decode: its size from the
/// header, its hash close to the one of its full pixels, turned as its
/// orientation says.
#[test]
fn large_jpegs_hash_from_a_reduced_decode() {
    let dir = tempfile::tempdir().expect("temp dir");
    let source = gradient(2000, 1000);
    let plain = dir.path().join("backdrop.jpg");
    jpeg(&plain, &source, &[]);
    let facts = ImageFacts::read(&plain).expect("reads");
    assert_eq!((facts.width, facts.height), (2000, 1000));
    let full = ImageFacts::from_image(&DynamicImage::ImageRgb8(source.clone()));
    assert_close(&facts.blurhash, &full.blurhash);

    let rotated = dir.path().join("portrait.jpg");
    jpeg(&rotated, &source, EXIF_ROTATE_90);
    let facts = ImageFacts::read(&rotated).expect("reads");
    assert_eq!((facts.width, facts.height), (1000, 2000), "shown upright");
    let full = ImageFacts::from_image(&DynamicImage::ImageRgb8(source).rotate90());
    assert_close(&facts.blurhash, &full.blurhash);
}

#[test]
fn unreadable_files_fail() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("broken.jpg");
    std::fs::write(&path, b"not an image").expect("writes");
    assert!(ImageFacts::read(&path).is_err());
    assert!(ImageFacts::read(&dir.path().join("missing.jpg")).is_err());
}

/// A PNG that only claims to be `width` by `height` RGB: a header and an
/// empty data chunk.
fn claimed_png(width: u32, height: u32) -> Vec<u8> {
    fn crc(bytes: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFF_u32;
        for byte in bytes {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = if crc & 1 == 1 {
                    (crc >> 1) ^ 0xEDB8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }
    let mut header = b"IHDR".to_vec();
    header.extend_from_slice(&width.to_be_bytes());
    header.extend_from_slice(&height.to_be_bytes());
    header.extend_from_slice(&[8, 2, 0, 0, 0]);
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png.extend_from_slice(&13_u32.to_be_bytes());
    png.extend_from_slice(&header);
    png.extend_from_slice(&crc(&header).to_be_bytes());
    // An empty zlib stream: the decoder reaches the pixels, then stops.
    let mut data = b"IDAT".to_vec();
    data.extend_from_slice(&[0x78, 0x9C, 0x03, 0x00, 0x00, 0x00, 0x00, 0x01]);
    png.extend_from_slice(&8_u32.to_be_bytes());
    png.extend_from_slice(&data);
    png.extend_from_slice(&crc(&data).to_be_bytes());
    png.extend_from_slice(&0_u32.to_be_bytes());
    png.extend_from_slice(b"IEND");
    png.extend_from_slice(&crc(b"IEND").to_be_bytes());
    png
}

/// Images claiming a huge size are refused before their pixels are
/// allocated: too wide, or (10000 by 10000 RGB, 300 MB) too much memory.
#[test]
fn huge_images_are_refused_by_their_header() {
    let folder = tempfile::tempdir().expect("a folder");
    for (width, height) in [(17_000, 100), (10_000, 10_000)] {
        let path = folder.path().join(format!("{width}x{height}.png"));
        std::fs::write(&path, claimed_png(width, height)).expect("writes");
        let error = ImageFacts::read(&path).expect_err("refused");
        let foxden_images::ImageReadError::Image(image::ImageError::Limits(_)) = error else {
            panic!("{width}x{height}: not a limit: {error:?}");
        };
    }
}
