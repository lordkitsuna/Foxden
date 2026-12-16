//! `TrickplaySheet`: one resolution of an item's trickplay thumbnails
//! (`BaseItemDto.Trickplay`), and the thumbnail of a moment in it, as
//! jellyfin-web's video OSD shows above the seek bar: tiles of
//! `tile_width` × `tile_height` thumbnails per image
//! (`/Videos/{id}/Trickplay/{width}/{index}.jpg`), one every `interval`
//! milliseconds.

/// One trickplay resolution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TrickplaySheet {
    /// A thumbnail's size in pixels.
    pub width: u32,
    pub height: u32,
    /// Thumbnails across and down one image.
    pub tile_width: u32,
    pub tile_height: u32,
    /// Milliseconds between thumbnails.
    pub interval_ms: u32,
}

/// Where a moment's thumbnail is: its image and its offset there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TileSpot {
    /// The image's index.
    pub image: u64,
    /// The thumbnail's top left corner in the image, in pixels.
    pub x: u64,
    pub y: u64,
}

impl TrickplaySheet {
    /// The thumbnail at `seconds`.
    #[must_use]
    pub fn spot(&self, seconds: f64) -> TileSpot {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a non-negative time in milliseconds fits"
        )]
        let millis = (seconds.max(0.0) * 1000.0) as u64;
        let thumbnail = millis / u64::from(self.interval_ms.max(1));
        let per_image = u64::from(self.tile_width.max(1)) * u64::from(self.tile_height.max(1));
        let within = thumbnail % per_image;
        let columns = u64::from(self.tile_width.max(1));
        TileSpot {
            image: thumbnail / per_image,
            x: within % columns * u64::from(self.width),
            y: within / columns * u64::from(self.height),
        }
    }
}

/// jellyfin-web's choice: the widest sheet at most `max_width` pixels
/// wide, else the narrowest.
#[must_use]
pub fn choose(sheets: &[TrickplaySheet], max_width: f64) -> Option<TrickplaySheet> {
    let fits = |sheet: &&TrickplaySheet| f64::from(sheet.width) <= max_width;
    sheets
        .iter()
        .filter(fits)
        .max_by_key(|sheet| sheet.width)
        .or_else(|| sheets.iter().min_by_key(|sheet| sheet.width))
        .copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sheet(width: u32) -> TrickplaySheet {
        TrickplaySheet {
            width,
            height: width * 9 / 16,
            tile_width: 10,
            tile_height: 10,
            interval_ms: 10_000,
        }
    }

    #[test]
    fn the_widest_that_fits_else_the_narrowest() {
        let sheets = [sheet(320), sheet(160), sheet(640)];
        assert_eq!(choose(&sheets, 400.0).map(|s| s.width), Some(320));
        assert_eq!(choose(&sheets, 100.0).map(|s| s.width), Some(160));
        assert_eq!(choose(&sheets, 1000.0).map(|s| s.width), Some(640));
        assert_eq!(choose(&[], 1000.0), None);
    }

    #[test]
    fn moments_land_on_their_tile() {
        let sheet = sheet(320);
        assert_eq!(
            sheet.spot(0.0),
            TileSpot {
                image: 0,
                x: 0,
                y: 0
            }
        );
        assert_eq!(
            sheet.spot(125.0),
            TileSpot {
                image: 0,
                x: 2 * 320,
                y: 180
            },
            "the 12th thumbnail: row 1, column 2"
        );
        assert_eq!(
            sheet.spot(1005.0),
            TileSpot {
                image: 1,
                x: 0,
                y: 0
            },
            "the 100th starts the second image"
        );
    }
}
