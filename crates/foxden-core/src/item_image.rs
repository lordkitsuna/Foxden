//! `ItemImage`: one image of an item (Jellyfin's `ItemImageInfo`).

use chrono::DateTime;
use chrono::Utc;

use crate::ImageSource;
use crate::ImageType;

/// `BaseItem.SupportedImageExtensions`, in preference order.
pub const IMAGE_EXTENSIONS: [&str; 7] = [".png", ".jpg", ".jpeg", ".webp", ".tbn", ".gif", ".svg"];

/// An image file of an item; images of one kind are in order (backdrops
/// 0, 1, ...).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemImage {
    pub kind: ImageType,
    pub path: String,
    /// The file's write time; with the item's path it makes the image tag.
    pub date_modified: Option<DateTime<Utc>>,
    /// Pixels; 0 until the image is read.
    pub width: i32,
    pub height: i32,
    pub blurhash: Option<String>,
    pub source: ImageSource,
}

impl ItemImage {
    /// Folder artwork at `path`, not read yet.
    #[must_use]
    pub const fn new(kind: ImageType, path: String, date_modified: Option<DateTime<Utc>>) -> Self {
        Self {
            kind,
            path,
            date_modified,
            width: 0,
            height: 0,
            blurhash: None,
            source: ImageSource::Folder,
        }
    }

    /// Whether `other` is the same file, unchanged (same kind, path and
    /// write time), so what was read from it still holds.
    #[must_use]
    pub fn is_same_file(&self, other: &Self) -> bool {
        self.kind == other.kind
            && self.path == other.path
            && self.date_modified == other.date_modified
    }
}
