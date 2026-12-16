//! `LibraryChanges`: the items a scan added, changed and removed, for
//! Jellyfin's `ItemAdded`/`ItemUpdated`/`ItemRemoved` library events.

use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;

/// What a scan did to the stored items.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LibraryChanges {
    pub added: Vec<ChangedItem>,
    pub updated: Vec<ChangedItem>,
    pub removed: Vec<ChangedItem>,
}

impl LibraryChanges {
    /// Whether nothing changed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.updated.is_empty() && self.removed.is_empty()
    }
}

/// An added, changed or removed item and the folder it is in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangedItem {
    pub id: ItemId,
    pub kind: ItemKind,
    pub name: String,
    pub is_folder: bool,
    /// Whether it has a path (`HasPathProtocol`).
    pub has_path: bool,
    pub parent_id: Option<ItemId>,
}

impl ChangedItem {
    /// The change to `item`.
    #[must_use]
    pub fn from_item(item: &Item) -> Self {
        Self {
            id: item.id,
            kind: item.kind,
            name: item.names.name.clone(),
            is_folder: item.is_folder,
            has_path: item.path.as_deref().is_some_and(|path| !path.is_empty()),
            parent_id: item.links.parent_id,
        }
    }
}
