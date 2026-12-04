//! `ScannedItem`: an item built by a scan, with what the scan knows about
//! it that `Item` does not hold yet.

use jf_core::Item;
use jf_core::ItemId;
use jf_core::ProviderIds;

/// A built item and its scan-side data.
#[derive(Debug, Clone, PartialEq)]
pub struct ScannedItem {
    pub item: Item,
    /// From ID tags in names (an NFO adds more in P7.6c).
    pub provider_ids: ProviderIds,
    /// Tracks: album artists (the artist folder until tags are read).
    pub album_artists: Vec<String>,
    /// Parent first, up to the root folder.
    pub ancestors: Vec<ItemId>,
}

impl ScannedItem {
    /// `item` with nothing else known yet.
    #[must_use]
    pub fn new(item: Item, ancestors: Vec<ItemId>) -> Self {
        Self {
            item,
            provider_ids: ProviderIds::default(),
            album_artists: Vec::new(),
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
