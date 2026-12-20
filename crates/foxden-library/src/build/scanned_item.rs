//! `ScannedItem`: an item built by a scan, with its ancestors and probed
//! media.

use std::path::PathBuf;

use foxden_core::Item;
use foxden_core::ItemId;
use foxden_db::ItemKeyframes;
use foxden_db::ItemMedia;

/// A built item, its NFO, and the ancestor list and probed media to save
/// for it.
#[derive(Debug, Clone, PartialEq)]
pub struct ScannedItem {
    pub item: Item,
    /// The item's NFO file, if it has one.
    pub nfo: Option<PathBuf>,
    /// A season's series NFO (`tvshow.nfo`), for its `<namedseason>`.
    pub series_nfo: Option<PathBuf>,
    /// Parent first, up to the root folder.
    pub ancestors: Vec<ItemId>,
    /// The streams, chapters and attachments of a file probed in this
    /// scan, to replace the stored ones.
    pub media: Option<ItemMedia>,
    /// The keyframes of a file probed in this scan, to replace the stored
    /// ones (set together with `media`).
    pub keyframes: Option<ItemKeyframes>,
    /// The stored file's write time changed (`BaseItem.HasChanged`): the
    /// data extracted from it is stale.
    pub file_changed: bool,
}

impl ScannedItem {
    /// `item` with nothing else known yet.
    #[must_use]
    pub fn new(item: Item, ancestors: Vec<ItemId>) -> Self {
        Self {
            item,
            nfo: None,
            series_nfo: None,
            ancestors,
            media: None,
            keyframes: None,
            file_changed: false,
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
