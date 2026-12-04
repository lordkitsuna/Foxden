//! `Library`: a library (Jellyfin virtual folder) as stored (ADR 0014).

use crate::ItemId;
use crate::LibraryOptions;
use crate::LibraryType;

/// A library: its `CollectionFolder` id, name, content type and settings.
/// The media folders are the options' `path_infos`.
#[derive(Debug, Clone, PartialEq)]
pub struct Library {
    pub id: ItemId,
    pub name: String,
    pub library_type: Option<LibraryType>,
    pub options: LibraryOptions,
}

impl Library {
    /// The API's `Locations`: the media folders, sorted (ordinal).
    #[must_use]
    pub fn locations(&self) -> Vec<&str> {
        let mut locations: Vec<&str> = self
            .options
            .path_infos
            .iter()
            .map(|info| info.path.as_str())
            .collect();
        locations.sort_unstable();
        locations
    }
}
