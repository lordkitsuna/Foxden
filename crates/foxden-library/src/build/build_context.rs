//! `BuildContext`: what item building needs from the server and the
//! library being scanned.

use std::path::Path;

use chrono::DateTime;
use chrono::Utc;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::Library;
use foxden_core::PathCase;

use crate::build::ContentTypeOverride;
use crate::walk::ScannedEntry;

/// The server's sort settings (`SortRemoveWords`, ...), owned.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SortSettings {
    pub remove_words: Vec<String>,
    pub remove_characters: Vec<String>,
    pub replace_characters: Vec<String>,
}

/// The server and library a build runs for.
#[derive(Debug, Clone, Copy)]
pub struct BuildContext<'a> {
    /// Jellyfin's program data path (ids of paths below it are relative).
    pub data_dir: &'a Path,
    /// `EnableCaseSensitiveItemIds`.
    pub path_case: PathCase,
    pub sort: &'a SortSettings,
    pub library: &'a Library,
    /// Creation time for items without a file time.
    pub now: DateTime<Utc>,
    /// Folders whose content type was set (`ContentTypes`).
    pub content_types: &'a [ContentTypeOverride],
    /// The server's `PreferredMetadataLanguage`, for libraries that set
    /// none.
    pub metadata_language: &'a str,
}

impl BuildContext<'_> {
    /// Jellyfin's id for an item of `kind` at `path`.
    ///
    /// # Panics
    /// For a kind without a .NET type (no scanned kind is one).
    #[must_use]
    pub fn id(&self, kind: ItemKind, path: &Path) -> ItemId {
        ItemId::from_key(
            kind,
            &path.to_string_lossy(),
            &self.data_dir.to_string_lossy(),
            self.path_case,
        )
        .expect("scanned kinds have a .NET type and a path")
    }

    /// A new item of `kind` for the file or folder `entry`, named `name`,
    /// in the library; dates from the entry (or now).
    #[must_use]
    pub fn new_item(
        &self,
        kind: ItemKind,
        entry: Option<&ScannedEntry>,
        path: &Path,
        name: &str,
    ) -> Item {
        let mut item = Item::new(self.id(kind, path), kind, name);
        item.path = Some(path.to_string_lossy().into_owned());
        item.links.top_parent_id = Some(self.library.id);
        item.is_folder = is_folder_kind(kind);
        let modified = entry.and_then(|entry| entry.modified).unwrap_or(self.now);
        item.dates.date_created = modified;
        item.dates.date_modified = modified;
        item
    }
}

/// Whether a scanned item of `kind` is a folder in Jellyfin.
fn is_folder_kind(kind: ItemKind) -> bool {
    matches!(
        kind,
        ItemKind::AggregateFolder
            | ItemKind::UserRootFolder
            | ItemKind::CollectionFolder
            | ItemKind::Folder
            | ItemKind::Series
            | ItemKind::Season
            | ItemKind::MusicAlbum
            | ItemKind::MusicArtist
            | ItemKind::Playlist
    )
}
