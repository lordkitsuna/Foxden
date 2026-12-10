//! `TrickplayInfo`: one width's set of trickplay tile sheets (Jellyfin's
//! `TrickplayInfo` entity), and where the sheets live.

use std::path::Path;
use std::path::PathBuf;

use crate::ItemId;

/// The thumbnails of one item at one width, `tile_width` by `tile_height`
/// to a sheet (`0.jpg`, `1.jpg`, ... in row-major order).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrickplayInfo {
    pub item_id: ItemId,
    /// Thumbnail width in pixels (the key: one set per width).
    pub width: i32,
    /// Thumbnail height in pixels.
    pub height: i32,
    /// Thumbnails across a sheet.
    pub tile_width: i32,
    /// Thumbnails down a sheet.
    pub tile_height: i32,
    /// Thumbnails in all sheets.
    pub thumbnail_count: i32,
    /// Milliseconds between thumbnails.
    pub interval: i32,
    /// Peak bits per second of the sheets.
    pub bandwidth: i32,
}

impl TrickplayInfo {
    /// Thumbnails on one sheet.
    #[must_use]
    pub const fn tiles_per_sheet(&self) -> i32 {
        self.tile_width * self.tile_height
    }

    /// Sheets in the set (the last may be partly filled).
    #[must_use]
    pub const fn sheet_count(&self) -> i32 {
        let per_sheet = self.tiles_per_sheet();
        if per_sheet <= 0 {
            return 0;
        }
        (self.thumbnail_count + per_sheet - 1) / per_sheet
    }

    /// The set's folder name (`trickplay_folder_name`).
    #[must_use]
    pub fn folder_name(&self) -> String {
        trickplay_folder_name(self.width, self.tile_width, self.tile_height)
    }
}

/// The bandwidth one sheet of `bytes` stands for, as Jellyfin computes
/// it: bits per thumbnail interval, rounded up
/// (`ceil(bytes * 8 / tile_width / tile_height / (interval / 1000))`); a
/// set's bandwidth is its sheets' largest.
#[must_use]
pub fn sheet_bandwidth(bytes: u64, tile_width: i32, tile_height: i32, interval: i32) -> i32 {
    let bits = u128::from(bytes) * 8 * 1000;
    let per = u128::from(tile_width.max(1).unsigned_abs())
        * u128::from(tile_height.max(1).unsigned_abs())
        * u128::from(interval.max(1).unsigned_abs());
    i32::try_from(bits.div_ceil(per)).unwrap_or(i32::MAX)
}

/// A trickplay set's folder name (`TrickplayManager.GetTrickplayDirectory`):
/// `{width} - {tile width}x{tile height}`.
#[must_use]
pub fn trickplay_folder_name(width: i32, tile_width: i32, tile_height: i32) -> String {
    format!("{width} - {tile_width}x{tile_height}")
}

/// Where a library keeps trickplay sheets (`SaveTrickplayWithMedia`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrickplayLocation {
    /// In the server's data folder, by item id.
    DataFolder,
    /// Beside the media file.
    WithMedia,
}

impl TrickplayLocation {
    /// The location a library's `SaveTrickplayWithMedia` asks for.
    #[must_use]
    pub const fn from_save_with_media(save_with_media: bool) -> Self {
        if save_with_media {
            Self::WithMedia
        } else {
            Self::DataFolder
        }
    }
}

/// Where an item's trickplay sets are kept (`PathManager.GetTrickplayDirectory`):
/// beside the media as `<file name>.trickplay` when the library saves them
/// with the media, else `<data>/trickplay/<first two characters of the
/// id>/<id>` (ids in Jellyfin's `D` format), `data` Jellyfin's `DataPath`
/// (`ServerPaths::internal_data_dir`).
#[must_use]
pub fn trickplay_dir(
    data: &Path,
    item_id: ItemId,
    media_path: &Path,
    location: TrickplayLocation,
) -> PathBuf {
    match location {
        TrickplayLocation::WithMedia => media_path.with_extension("trickplay"),
        TrickplayLocation::DataFolder => trickplay_data_dir(data, item_id),
    }
}

/// The trickplay folder of `item_id` below a data folder (Jellyfin's
/// `DataPath`, `ServerPaths::internal_data_dir` here):
/// `trickplay/<first two characters of the id>/<id>`.
#[must_use]
pub fn trickplay_data_dir(data: &Path, item_id: ItemId) -> PathBuf {
    let id = item_id.as_uuid().hyphenated().to_string();
    data.join("trickplay").join(&id[..2]).join(id)
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::*;
    use crate::ServerPaths;

    #[test]
    fn bandwidth_is_bits_per_interval_rounded_up() {
        // 40 000 bytes over 100 thumbnails of 10 s: 320 bits/s.
        assert_eq!(sheet_bandwidth(40_000, 10, 10, 10_000), 320);
        assert_eq!(sheet_bandwidth(40_001, 10, 10, 10_000), 321);
        // Short intervals raise it: 1 s gives ten times as much.
        assert_eq!(sheet_bandwidth(40_000, 10, 10, 1_000), 3200);
    }

    fn info(thumbnail_count: i32) -> TrickplayInfo {
        TrickplayInfo {
            item_id: ItemId::from_uuid(Uuid::nil()),
            width: 320,
            height: 180,
            tile_width: 10,
            tile_height: 10,
            thumbnail_count,
            interval: 10_000,
            bandwidth: 0,
        }
    }

    #[test]
    fn sheets_round_up() {
        assert_eq!(info(0).sheet_count(), 0);
        assert_eq!(info(100).sheet_count(), 1);
        assert_eq!(info(101).sheet_count(), 2);
        assert_eq!(info(100).folder_name(), "320 - 10x10");
    }

    #[test]
    fn folders_follow_jellyfin() {
        let paths = ServerPaths::new(
            Path::new("/srv/jf"),
            None,
            None,
            None,
            Path::new("/srv/web"),
        );
        let id =
            ItemId::from_uuid(Uuid::parse_str("4c1e1b5c3f2d4a6b8e9f0a1b2c3d4e5f").expect("an id"));
        assert_eq!(
            trickplay_dir(
                &paths.internal_data_dir(),
                id,
                Path::new("/m/Heat (1995).mkv"),
                TrickplayLocation::DataFolder
            ),
            Path::new("/srv/jf/data/trickplay/4c/4c1e1b5c-3f2d-4a6b-8e9f-0a1b2c3d4e5f")
        );
        assert_eq!(
            trickplay_dir(
                &paths.internal_data_dir(),
                id,
                Path::new("/m/Heat (1995).mkv"),
                TrickplayLocation::WithMedia
            ),
            Path::new("/m/Heat (1995).trickplay")
        );
    }
}
