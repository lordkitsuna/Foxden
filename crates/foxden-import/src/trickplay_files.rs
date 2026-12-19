//! `TrickplayFiles`: Jellyfin's trickplay tile sheets kept in its data
//! folder, copied into ours under the items' ids here (sheets kept beside
//! the media stay where they are).

use std::fs;
use std::path::Path;

use foxden_core::ItemId;
use foxden_core::TrickplayStore;

use crate::file_copy::FileCopy;
use crate::import_error::ImportError;
use crate::item_ids::ItemIds;
use crate::jellyfin_source::JellyfinSource;
use crate::source_values;

/// The sheets to copy, and what could not be found.
#[derive(Debug, Default)]
pub(crate) struct TrickplayFiles {
    pub files: Vec<FileCopy>,
    pub notes: Vec<String>,
}

/// A `TrickplayInfos` row's key and layout.
struct StoredSet {
    item_id: String,
    width: i32,
    tile_width: i32,
    tile_height: i32,
}

impl TrickplayFiles {
    /// The sheets of the imported items' trickplay sets, from Jellyfin's
    /// data folder into `trickplay` (ours, `TrickplayStore::root`).
    ///
    /// # Errors
    /// The query fails, a value is not as Jellyfin stores it, or a folder
    /// cannot be listed.
    pub(crate) fn read(
        source: &JellyfinSource,
        trickplay: &Path,
        imported: &ItemIds,
    ) -> Result<Self, ImportError> {
        let stored = source_values::rows(
            source.connection(),
            "reading trickplay sets",
            "SELECT ItemId, Width, TileWidth, TileHeight FROM TrickplayInfos",
            |row| {
                Ok(StoredSet {
                    item_id: row.get("ItemId")?,
                    width: row.get("Width")?,
                    tile_width: row.get("TileWidth")?,
                    tile_height: row.get("TileHeight")?,
                })
            },
        )?;
        let mut copies = Self::default();
        let mut elsewhere = 0;
        for set in stored {
            let Some(ours) = imported.get_stored(&set.item_id)? else {
                continue;
            };
            let jellyfin_id = ItemId::from_uuid(source_values::guid(&set.item_id)?);
            let folder =
                foxden_core::trickplay_folder_name(set.width, set.tile_width, set.tile_height);
            let jellyfin_root = TrickplayStore::default_root(&source.folders().data);
            let from = foxden_core::trickplay_item_dir(&jellyfin_root, jellyfin_id).join(&folder);
            if !from.is_dir() {
                elsewhere += 1;
                continue;
            }
            let to = foxden_core::trickplay_item_dir(trickplay, ours).join(&folder);
            let entries = fs::read_dir(&from).map_err(|error| ImportError::io(&from, error))?;
            for entry in entries {
                let entry = entry.map_err(|error| ImportError::io(&from, error))?;
                let path = entry.path();
                if path.is_file() {
                    copies.files.push(FileCopy {
                        to: to.join(entry.file_name()),
                        from: path,
                    });
                }
            }
        }
        if elsewhere > 0 {
            copies.notes.push(format!(
                "{elsewhere} trickplay sets have no sheets in Jellyfin's data folder \
                 (kept beside the media, or missing)"
            ));
        }
        Ok(copies)
    }
}
