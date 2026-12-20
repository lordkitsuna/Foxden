//! `NfoProvider`: Kodi NFO files (Jellyfin's `BaseNfoProvider` family,
//! named `Nfo`), the one local provider enabled.

use std::path::PathBuf;

use foxden_core::Item;
use foxden_core::ItemKind;

use crate::build::LocalMetadata;
use crate::build::LocalMetadataProvider;
use crate::build::ScannedItem;
use crate::metadata;
use crate::metadata::ItemMetadata;

/// Reads the NFO the build found for an item.
#[derive(Debug, Clone, Copy, Default)]
pub struct NfoProvider;

impl NfoProvider {
    /// Its `LocalMetadataReaderOrder` name.
    pub const NAME: &'static str = "Nfo";
}

impl LocalMetadataProvider for NfoProvider {
    fn name(&self) -> &str {
        Self::NAME
    }

    fn source(&self, item: &ScannedItem) -> Option<PathBuf> {
        item.nfo.clone()
    }

    fn read(&self, item: &Item, document: &str) -> Option<LocalMetadata> {
        Some(parse(item.kind, document))
    }
}

/// The NFO reader for the item's kind.
fn parse(kind: ItemKind, document: &str) -> LocalMetadata {
    match kind {
        ItemKind::Movie | ItemKind::Video | ItemKind::MusicVideo => {
            let nfo = metadata::read_movie(document);
            LocalMetadata {
                metadata: ItemMetadata::from_movie(&nfo),
                images: nfo.common.images,
            }
        }
        ItemKind::Series => {
            let nfo = metadata::read_series(document);
            LocalMetadata {
                metadata: ItemMetadata::from_series(&nfo),
                images: nfo.common.images,
            }
        }
        ItemKind::Season => {
            let nfo = metadata::read_season(document);
            LocalMetadata {
                metadata: ItemMetadata::from_season(&nfo),
                images: nfo.common.images,
            }
        }
        ItemKind::Episode => {
            let nfo = metadata::read_episode(document);
            LocalMetadata {
                metadata: ItemMetadata::from_episode(&nfo),
                images: nfo.common.images,
            }
        }
        _ => {
            let nfo = metadata::read_item_nfo(document);
            LocalMetadata {
                metadata: ItemMetadata::from_nfo(&nfo),
                images: nfo.images,
            }
        }
    }
}
