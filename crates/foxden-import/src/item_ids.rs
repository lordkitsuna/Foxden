//! `ItemIds`: the imported items' ids, from Jellyfin's to this server's.
//! They are the same unless a media folder moved (`--map`): an item's id
//! is the hash of its path, so an item whose path changed gets the id a
//! scan here gives it, and every row that refers to it follows.

use std::collections::HashMap;

use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::PathCase;

use crate::import_error::ImportError;
use crate::source_values;

/// Jellyfin's id of each imported item, with its id here.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ItemIds {
    ids: HashMap<ItemId, ItemId>,
}

/// Where an item was for Jellyfin, and where it is here.
pub(crate) struct ItemMove<'a> {
    pub kind: ItemKind,
    pub jellyfin_id: ItemId,
    /// The path as stored, and Jellyfin's program data folder.
    pub stored_path: Option<&'a str>,
    pub stored_program_data: &'a str,
    /// The path here, and this server's program data folder.
    pub path: Option<&'a str>,
    pub program_data: &'a str,
}

impl ItemIds {
    /// Records an imported item, returning its id here: the hash of its
    /// new path when Jellyfin's id is the hash of its stored path (in
    /// either case mode), else Jellyfin's id.
    pub(crate) fn insert(&mut self, item: &ItemMove<'_>) -> ItemId {
        let id = new_id(item).unwrap_or(item.jellyfin_id);
        self.ids.insert(item.jellyfin_id, id);
        id
    }

    /// The id here of the item Jellyfin calls `jellyfin_id`, if imported.
    pub(crate) fn get(&self, jellyfin_id: ItemId) -> Option<ItemId> {
        self.ids.get(&jellyfin_id).copied()
    }

    /// `get` for a stored GUID.
    ///
    /// # Errors
    /// `text` is not a GUID.
    pub(crate) fn get_stored(&self, text: &str) -> Result<Option<ItemId>, ImportError> {
        Ok(self.get(ItemId::from_uuid(source_values::guid(text)?)))
    }

    /// Forgets an item that is not imported after all, by its id here.
    pub(crate) fn remove_ours(&mut self, ours: ItemId) {
        self.ids.retain(|_, id| *id != ours);
    }

    /// `id` (Jellyfin's) as it is here: the item's new id if it moved,
    /// else unchanged (an item not imported, a view).
    pub(crate) fn follow(&self, id: ItemId) -> ItemId {
        self.get(id).unwrap_or(id)
    }

    /// The changed ids, Jellyfin's with ours.
    pub(crate) fn moved(&self) -> impl Iterator<Item = (ItemId, ItemId)> {
        self.ids
            .iter()
            .filter(|(jellyfin, ours)| jellyfin != ours)
            .map(|(jellyfin, ours)| (*jellyfin, *ours))
    }
}

fn new_id(item: &ItemMove<'_>) -> Option<ItemId> {
    let (stored, path) = (item.stored_path?, item.path?);
    for case in [PathCase::Sensitive, PathCase::Insensitive] {
        let jellyfin = ItemId::from_key(item.kind, stored, item.stored_program_data, case);
        if jellyfin == Some(item.jellyfin_id) {
            return ItemId::from_key(item.kind, path, item.program_data, case);
        }
    }
    None
}
