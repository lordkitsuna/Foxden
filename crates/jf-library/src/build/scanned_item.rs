//! `ScannedItem`: an item built by a scan, with its ancestors.

use std::path::PathBuf;

use jf_core::Item;
use jf_core::ItemId;

/// A built item, its NFO and the ancestor list to save for it.
#[derive(Debug, Clone, PartialEq)]
pub struct ScannedItem {
    pub item: Item,
    /// The item's NFO file, if it has one.
    pub nfo: Option<PathBuf>,
    /// Parent first, up to the root folder.
    pub ancestors: Vec<ItemId>,
}

impl ScannedItem {
    /// `item` with nothing else known yet.
    #[must_use]
    pub fn new(item: Item, ancestors: Vec<ItemId>) -> Self {
        Self {
            item,
            nfo: None,
            ancestors,
        }
    }

    /// The ancestors of a child of this item: this item, then its
    /// ancestors.
    #[must_use]
    pub fn child_ancestors(&self) -> Vec<ItemId> {
        let mut chain = Vec::with_capacity(self.ancestors.len() + 1);
        chain.push(self.item.id);
        chain.extend(self.ancestors.iter().copied());
        chain
    }
}
