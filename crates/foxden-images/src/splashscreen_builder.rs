//! `SplashscreenBuilder`: Jellyfin's splashscreen, a tilted wall of library
//! posters and backdrops (`Jellyfin.Drawing.Skia.SplashscreenBuilder`).

use std::fs;
use std::path::Path;
use std::path::PathBuf;

use image::DynamicImage;
use image::ImageFormat;
use image::Rgb;
use image::RgbImage;
use image::imageops;

use crate::image_processor;
use crate::image_size::ImageSize;
use crate::perspective::Perspective;

/// The finished image's size.
pub const SPLASHSCREEN_WIDTH: u32 = 1920;
pub const SPLASHSCREEN_HEIGHT: u32 = 1080;
/// Rows on the wall; each takes a start in the poster/backdrop pattern.
pub const SPLASHSCREEN_ROWS: usize = 6;

// The wall is drawn larger than the result, then tilted into it.
const WALL_WIDTH: u32 = SPLASHSCREEN_WIDTH * 3;
const WALL_HEIGHT: u32 = SPLASHSCREEN_HEIGHT * 2;
const TILE_HEIGHT: u32 = WALL_HEIGHT / 6;
const SPACING: u32 = 20;
/// How far each row starts right of the one above.
const ROW_INDENT: u32 = 75;
/// The pattern repeats every five tiles: poster, backdrop, poster, poster,
/// backdrop.
const PATTERN_LENGTH: u8 = 5;

/// Jellyfin's tilt (`Transform3D`), from the wall into the result.
const TILT: Perspective = Perspective::new([
    [0.324_108_899, -0.244_337_708, 42.040_771_5],
    [0.037_760_902_2, 0.563_934_922, -198.104_706],
    [-9.089_593_37e-5, 6.852_420_48e-5, 0.988_209_724],
]);

#[derive(Debug, thiserror::Error)]
pub enum SplashscreenError {
    #[error("not enough valid pictures provided to create a splashscreen")]
    NotEnoughImages,
    #[error("cannot write the splashscreen")]
    Write(#[source] image::ImageError),
    #[error("cannot move the splashscreen into place")]
    Rename(#[source] std::io::Error),
}

/// Draws the splashscreen from poster and backdrop files. Files that are
/// missing or don't decode are skipped, as in Jellyfin.
#[derive(Debug)]
pub struct SplashscreenBuilder<'a> {
    posters: Tiles<'a>,
    backdrops: Tiles<'a>,
}

impl<'a> SplashscreenBuilder<'a> {
    pub fn new(posters: &'a [PathBuf], backdrops: &'a [PathBuf]) -> Self {
        Self {
            posters: Tiles::new(posters),
            backdrops: Tiles::new(backdrops),
        }
    }

    /// The splashscreen. `row_starts` place each row in the tile pattern
    /// (taken modulo 5); Jellyfin picks them at random.
    pub fn draw(
        mut self,
        row_starts: [u8; SPLASHSCREEN_ROWS],
    ) -> Result<RgbImage, SplashscreenError> {
        let wall = self.wall(row_starts)?;
        Ok(TILT.draw(wall, SPLASHSCREEN_WIDTH, SPLASHSCREEN_HEIGHT))
    }

    /// Draws the splashscreen into a PNG file at `path`, replacing it only
    /// once the new one is complete.
    pub fn write(
        self,
        row_starts: [u8; SPLASHSCREEN_ROWS],
        path: &Path,
    ) -> Result<(), SplashscreenError> {
        let image = self.draw(row_starts)?;
        let partial = path.with_extension("png.partial");
        image
            .save_with_format(&partial, ImageFormat::Png)
            .map_err(SplashscreenError::Write)?;
        fs::rename(&partial, path).map_err(SplashscreenError::Rename)
    }

    /// Rows of tiles scaled to one height, each row shifted right of the
    /// last, on black.
    fn wall(&mut self, row_starts: [u8; SPLASHSCREEN_ROWS]) -> Result<RgbImage, SplashscreenError> {
        let mut wall = RgbImage::new(WALL_WIDTH, WALL_HEIGHT);
        for (row, start) in (0_u32..).zip(row_starts) {
            let mut step = start % PATTERN_LENGTH;
            let mut x = row * ROW_INDENT;
            let y = row * (TILE_HEIGHT + SPACING);
            while x < WALL_WIDTH {
                let tiles = if matches!(step, 0 | 2 | 3) {
                    &mut self.posters
                } else {
                    &mut self.backdrops
                };
                let tile = tiles
                    .next_valid()
                    .ok_or(SplashscreenError::NotEnoughImages)?;
                imageops::replace(&mut wall, tile, i64::from(x), i64::from(y));
                x += tile.width() + SPACING;
                step = (step + 1) % PATTERN_LENGTH;
            }
        }
        Ok(wall)
    }
}

/// Image files read on first use, scaled to the tile height.
#[derive(Debug)]
struct Tiles<'a> {
    paths: &'a [PathBuf],
    next: usize,
    loaded: Vec<Tile>,
}

#[derive(Debug)]
enum Tile {
    Unread,
    Unusable,
    Ready(RgbImage),
}

impl<'a> Tiles<'a> {
    fn new(paths: &'a [PathBuf]) -> Self {
        let mut loaded = Vec::new();
        loaded.resize_with(paths.len(), || Tile::Unread);
        Self {
            paths,
            next: 0,
            loaded,
        }
    }

    /// The next usable tile after the last one, wrapping around
    /// (`SkiaHelper.GetNextValidImage`); `None` when none is usable.
    fn next_valid(&mut self) -> Option<&RgbImage> {
        let found = (0..self.paths.len()).find_map(|_| {
            if self.next >= self.paths.len() {
                self.next = 0;
            }
            let index = self.next;
            self.next += 1;
            if matches!(self.loaded[index], Tile::Unread) {
                self.loaded[index] = load(&self.paths[index]);
            }
            matches!(self.loaded[index], Tile::Ready(_)).then_some(index)
        })?;
        match &self.loaded[found] {
            Tile::Ready(tile) => Some(tile),
            Tile::Unread | Tile::Unusable => unreachable!("only ready tiles are found"),
        }
    }
}

fn load(path: &Path) -> Tile {
    let image = match image_processor::decode(path) {
        Ok(image) => image,
        Err(error) => {
            tracing::debug!(path = %path.display(), %error, "skipping a splashscreen image");
            return Tile::Unusable;
        }
    };
    let width =
        u64::from(TILE_HEIGHT) * u64::from(image.width()) / u64::from(image.height().max(1));
    let width = u32::try_from(width.min(u64::from(WALL_WIDTH))).expect("capped at the wall width");
    let target = ImageSize {
        width,
        height: TILE_HEIGHT,
    };
    let opaque = DynamicImage::ImageRgb8(on_black(image));
    let Ok(pixels) = image_processor::resize(&opaque, target) else {
        tracing::debug!(path = %path.display(), "cannot scale a splashscreen image");
        return Tile::Unusable;
    };
    RgbImage::from_raw(pixels.size.width, pixels.size.height, pixels.data)
        .map_or(Tile::Unusable, Tile::Ready)
}

/// `image` drawn over black, as on Jellyfin's black wall.
pub(crate) fn on_black(image: DynamicImage) -> RgbImage {
    if !image.color().has_alpha() {
        return image.into_rgb8();
    }
    let rgba = image.into_rgba8();
    RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let [red, green, blue, alpha] = rgba.get_pixel(x, y).0;
        let scale = |channel: u8| {
            u8::try_from(u16::from(channel) * u16::from(alpha) / 255)
                .expect("a scaled byte fits a byte")
        };
        Rgb([scale(red), scale(green), scale(blue)])
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_image(folder: &Path, name: &str, width: u32, height: u32, color: Rgb<u8>) -> PathBuf {
        let path = folder.join(name);
        RgbImage::from_pixel(width, height, color)
            .save(&path)
            .expect("writes the test image");
        path
    }

    #[test]
    fn draws_a_full_size_png_from_posters_and_backdrops() {
        let folder = tempfile::tempdir().expect("a temporary folder");
        let posters = vec![write_image(
            folder.path(),
            "poster.png",
            20,
            30,
            Rgb([255, 0, 0]),
        )];
        let backdrops = vec![
            folder.path().join("missing.jpg"),
            write_image(folder.path(), "backdrop.png", 32, 18, Rgb([0, 0, 255])),
        ];
        let output = folder.path().join("splashscreen.png");
        SplashscreenBuilder::new(&posters, &backdrops)
            .write([0, 1, 2, 3, 4, 5], &output)
            .expect("draws");
        let drawn = image::open(&output).expect("a readable PNG").into_rgb8();
        assert_eq!(
            drawn.dimensions(),
            (SPLASHSCREEN_WIDTH, SPLASHSCREEN_HEIGHT),
            "full size"
        );
        let red = drawn
            .pixels()
            .filter(|pixel| pixel.0[0] > 200 && pixel.0[2] < 50)
            .count();
        let blue = drawn
            .pixels()
            .filter(|pixel| pixel.0[2] > 200 && pixel.0[0] < 50)
            .count();
        assert!(red > 10_000, "posters show: {red}");
        assert!(blue > 10_000, "backdrops show: {blue}");
        assert!(
            !folder.path().join("splashscreen.png.partial").exists(),
            "no partial file is left"
        );
    }

    #[test]
    fn the_wall_follows_jellyfins_pattern() {
        let folder = tempfile::tempdir().expect("a temporary folder");
        // Posters 240 wide and backdrops 640 wide once scaled to 360 high.
        let posters = vec![write_image(
            folder.path(),
            "poster.png",
            2,
            3,
            Rgb([255, 0, 0]),
        )];
        let backdrops = vec![write_image(
            folder.path(),
            "backdrop.png",
            16,
            9,
            Rgb([0, 0, 255]),
        )];
        let mut builder = SplashscreenBuilder::new(&posters, &backdrops);
        let wall = builder.wall([1, 0, 0, 0, 0, 0]).expect("draws");
        // Row 0 starts with a backdrop, then a poster after a 20 pixel gap.
        assert_eq!(wall.get_pixel(10, 10), &Rgb([0, 0, 255]), "backdrop first");
        assert_eq!(wall.get_pixel(645, 10), &Rgb([0, 0, 0]), "the gap");
        assert_eq!(wall.get_pixel(670, 10), &Rgb([255, 0, 0]), "then a poster");
        // Row 1 starts 75 right and 380 down with a poster.
        assert_eq!(wall.get_pixel(70, 390), &Rgb([0, 0, 0]), "the indent");
        assert_eq!(wall.get_pixel(80, 390), &Rgb([255, 0, 0]), "row 1 poster");
    }

    #[test]
    fn too_few_images_is_an_error() {
        let posters = vec![PathBuf::from("/nonexistent/poster.jpg")];
        let error = SplashscreenBuilder::new(&posters, &[])
            .draw([0; SPLASHSCREEN_ROWS])
            .expect_err("nothing to draw");
        assert!(
            matches!(error, SplashscreenError::NotEnoughImages),
            "{error:?}"
        );
    }
}
