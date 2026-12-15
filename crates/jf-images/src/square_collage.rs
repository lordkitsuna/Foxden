//! `square_collage`: the square collage of Jellyfin's dynamic images for
//! playlists and genres (`StripCollageBuilder.BuildSquareCollage`): a
//! 2x2 grid filled column by column, each picture stretched to its
//! cell, taking the next usable file each time and starting over at the
//! first when they run out (`SkiaHelper.GetNextValidImage`), so one
//! picture fills all four cells. Drawn on black and encoded as PNG.

use std::io::Cursor;
use std::path::Path;
use std::path::PathBuf;

use image::DynamicImage;
use image::ImageFormat;
use image::RgbImage;
use image::imageops;

use crate::image_processor;
use crate::image_size::ImageSize;
use crate::splashscreen_builder;

/// Jellyfin's size for square collages (`CreateSquareCollage`).
pub const COLLAGE_SIZE: u32 = 600;

/// The collage of `paths` as a PNG, `size` pixels square; `None` when no
/// file decodes or the PNG cannot be encoded.
#[must_use]
pub fn square_collage(paths: &[PathBuf], size: u32) -> Option<Vec<u8>> {
    let cell = ImageSize {
        width: size / 2,
        height: size / 2,
    };
    let mut cells: Vec<Option<RgbImage>> = vec![None; paths.len()];
    let mut usable = vec![true; paths.len()];
    let mut canvas = RgbImage::new(size, size);
    let mut next = 0;
    let mut drawn = false;
    for x in 0..2 {
        for y in 0..2 {
            let Some(index) = next_usable(paths, &mut cells, &mut usable, &mut next, cell) else {
                continue;
            };
            if let Some(picture) = &cells[index] {
                imageops::replace(
                    &mut canvas,
                    picture,
                    i64::from(x * cell.width),
                    i64::from(y * cell.height),
                );
                drawn = true;
            }
        }
    }
    if !drawn {
        return None;
    }
    let mut png = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(canvas)
        .write_to(&mut png, ImageFormat::Png)
        .ok()?;
    Some(png.into_inner())
}

/// The index of the next usable picture from `next` on, wrapping around
/// once; each file is read and scaled on first use.
fn next_usable(
    paths: &[PathBuf],
    cells: &mut [Option<RgbImage>],
    usable: &mut [bool],
    next: &mut usize,
    cell: ImageSize,
) -> Option<usize> {
    for _ in 0..paths.len() {
        if *next >= paths.len() {
            *next = 0;
        }
        let index = *next;
        *next += 1;
        if !usable[index] {
            continue;
        }
        if cells[index].is_none() {
            cells[index] = scaled(&paths[index], cell);
            usable[index] = cells[index].is_some();
        }
        if usable[index] {
            return Some(index);
        }
    }
    None
}

/// The picture at `path` stretched to `cell`, over black.
fn scaled(path: &Path, cell: ImageSize) -> Option<RgbImage> {
    let image = match image_processor::decode(path) {
        Ok(image) => image,
        Err(error) => {
            tracing::debug!(path = %path.display(), %error, "skipping a collage picture");
            return None;
        }
    };
    let opaque = DynamicImage::ImageRgb8(splashscreen_builder::on_black(image));
    let pixels = image_processor::resize(&opaque, cell).ok()?;
    RgbImage::from_raw(pixels.size.width, pixels.size.height, pixels.data)
}

#[cfg(test)]
mod tests {
    use image::Rgb;

    use super::*;

    fn solid(folder: &Path, name: &str, color: [u8; 3]) -> PathBuf {
        let path = folder.join(name);
        RgbImage::from_pixel(40, 60, Rgb(color))
            .save(&path)
            .expect("written");
        path
    }

    #[test]
    fn cells_fill_by_column_and_wrap_around() {
        let folder = tempfile::tempdir().expect("temp dir");
        let red = solid(folder.path(), "red.png", [255, 0, 0]);
        let blue = solid(folder.path(), "blue.png", [0, 0, 255]);
        let broken = folder.path().join("broken.png");
        std::fs::write(&broken, b"not a picture").expect("written");
        let png = square_collage(&[red, broken, blue], 100).expect("a collage");
        let image = image::load_from_memory(&png).expect("decodes").into_rgb8();
        assert_eq!(image.dimensions(), (100, 100));
        // Left column: red, blue; right column: red again, blue.
        assert_eq!(image.get_pixel(25, 25).0, [255, 0, 0]);
        assert_eq!(image.get_pixel(25, 75).0, [0, 0, 255]);
        assert_eq!(image.get_pixel(75, 25).0, [255, 0, 0]);
        assert_eq!(image.get_pixel(75, 75).0, [0, 0, 255]);
    }

    #[test]
    fn nothing_usable_makes_no_collage() {
        assert!(square_collage(&[PathBuf::from("/nowhere.png")], 100).is_none());
        assert!(square_collage(&[], 100).is_none());
    }
}
