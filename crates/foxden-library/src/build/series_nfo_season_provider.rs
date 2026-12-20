//! `SeriesNfoSeasonProvider`: a season's name from its series'
//! `tvshow.nfo` (`<namedseason number="N">`), as Jellyfin's provider of
//! that name reads it. It runs after `NfoProvider`, so a `season.nfo`
//! wins; like Jellyfin's, it has metadata whenever the series NFO can be
//! read, so the season is marked refreshed.

use std::path::PathBuf;

use foxden_core::Item;
use foxden_core::ItemKind;

use crate::build::LocalMetadata;
use crate::build::LocalMetadataProvider;
use crate::build::NfoProvider;
use crate::build::ScannedItem;
use crate::metadata;

/// Reads season names from the series NFO.
#[derive(Debug, Clone, Copy, Default)]
pub struct SeriesNfoSeasonProvider;

impl LocalMetadataProvider for SeriesNfoSeasonProvider {
    /// Jellyfin names it `Nfo` too, so `LocalMetadataReaderOrder` places
    /// it with the NFO reader.
    fn name(&self) -> &str {
        NfoProvider::NAME
    }

    fn source(&self, item: &ScannedItem) -> Option<PathBuf> {
        if item.item.kind != ItemKind::Season {
            return None;
        }
        item.series_nfo.clone()
    }

    fn read(&self, item: &Item, document: &str) -> Option<LocalMetadata> {
        let mut local = LocalMetadata::default();
        if let Some(index) = item.index_number {
            local.metadata.names.name = metadata::read_series(document)
                .named_seasons
                .into_iter()
                .find(|season| season.number == index)
                .map(|season| season.name);
        }
        Some(local)
    }
}

#[cfg(test)]
mod tests {
    use foxden_core::ItemId;

    use super::*;

    fn season(index: Option<i32>) -> Item {
        let mut item = Item::new(
            ItemId::from_uuid(uuid::Uuid::nil()),
            ItemKind::Season,
            "Season 2",
        );
        item.index_number = index;
        item
    }

    #[test]
    fn the_named_season_for_the_index() {
        let nfo = "<tvshow><title>Show</title><namedseason number=\"1\">First</namedseason>\
            <namedseason number=\"2\">The Long Winter</namedseason></tvshow>";
        let read = |item: &Item| {
            SeriesNfoSeasonProvider
                .read(item, nfo)
                .and_then(|local| local.metadata.names.name)
        };
        assert_eq!(read(&season(Some(2))).as_deref(), Some("The Long Winter"));
        assert_eq!(read(&season(Some(3))), None, "no entry: name kept");
        assert_eq!(read(&season(None)), None, "no index");
        assert!(
            SeriesNfoSeasonProvider
                .read(&season(Some(3)), nfo)
                .is_some(),
            "still metadata, as in Jellyfin"
        );
    }
}
