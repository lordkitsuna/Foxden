//! Items for the series of a TV library: series, seasons, episodes and
//! series extras.

use std::collections::HashMap;
use std::path::PathBuf;

use chrono::DateTime;
use chrono::Utc;
use foxden_core::EpisodeData;
use foxden_core::ItemKind;
use foxden_core::MediaType;

use crate::build::BuildContext;
use crate::build::ScannedItem;
use crate::build::artwork;
use crate::build::extra_items;
use crate::build::version_items;
use crate::metadata::FolderEntry;
use crate::metadata::ImageOwner;
use crate::metadata::ImageOwnerKind;
use crate::metadata::SeasonContext;
use crate::resolve::ResolvedEpisode;
use crate::resolve::ResolvedSeason;
use crate::resolve::ResolvedSeries;
use crate::walk::FolderTree;

/// For each series (child of `library`): the series, its seasons, its
/// episodes (children of their season) and extras.
#[must_use]
pub fn series_items(
    context: &BuildContext<'_>,
    tree: &FolderTree,
    all_series: &[ResolvedSeries],
    library: &ScannedItem,
) -> Vec<ScannedItem> {
    let mut items = Vec::new();
    for series in all_series {
        let mut item = context.new_item(
            ItemKind::Series,
            tree.entry(&series.path),
            &series.path,
            &series.name,
        );
        item.links.parent_id = Some(library.item.id);
        item.dates.production_year = series.production_year;
        item.images = artwork::artwork(
            tree,
            &folder_owner(ImageOwnerKind::Series, &series.path),
            &series.path,
        );
        let series_entries = artwork::folder_entries(tree, &series.path);
        let mut scanned = ScannedItem::new(item, library.child_ancestors());
        scanned.item.provider_ids = series.provider_ids.clone();
        scanned.nfo.clone_from(&series.nfo);
        let series_id = scanned.item.id;
        let mut seasons: HashMap<PathBuf, ScannedItem> = HashMap::new();
        for season in &series.seasons {
            let season_item = season_item(context, tree, series, season, &scanned, &series_entries);
            seasons.insert(season.path.clone(), season_item);
        }
        let mut episodes = Vec::new();
        for episode in &series.episodes {
            let parent = seasons.get(&episode.season).unwrap_or(&scanned);
            let episode_item = episode_item(context, tree, episode, series_id, parent);
            let versions = version_items::version_items(
                context,
                tree,
                &episode.path,
                &episode.versions,
                episode_item.item.id,
            );
            episodes.push(episode_item);
            episodes.extend(versions);
        }
        let extras = extra_items::extra_items(context, tree, &series.extras, series_id);
        items.push(scanned);
        let mut season_items: Vec<ScannedItem> = seasons.into_values().collect();
        season_items.sort_by(|left, right| left.item.path.cmp(&right.item.path));
        items.extend(season_items);
        items.extend(episodes);
        items.extend(extras);
    }
    items
}

/// A season of `series` (its item `parent`), with its artwork.
fn season_item(
    context: &BuildContext<'_>,
    tree: &FolderTree,
    series: &ResolvedSeries,
    season: &ResolvedSeason,
    parent: &ScannedItem,
    series_entries: &[FolderEntry],
) -> ScannedItem {
    let mut item = context.new_item(
        ItemKind::Season,
        tree.entry(&season.path),
        &season.path,
        &season.name,
    );
    item.links.parent_id = Some(parent.item.id);
    item.links.series_id = Some(parent.item.id);
    item.index_number = season.index_number;
    let owner = ImageOwner {
        kind: ImageOwnerKind::Season,
        path: &season.path,
        in_mixed_folder: false,
        season: season.index_number.map(|number| SeasonContext {
            number,
            name: &season.name,
            series_entries,
        }),
    };
    // A season folder that is the series folder has no images of
    // its own there.
    item.images = if season.path == series.path {
        Vec::new()
    } else {
        artwork::artwork(tree, &owner, &season.path)
    };
    let mut season_item = ScannedItem::new(item, parent.child_ancestors());
    season_item.nfo.clone_from(&season.nfo);
    season_item.series_nfo.clone_from(&series.nfo);
    season_item
}

fn episode_item(
    context: &BuildContext<'_>,
    tree: &FolderTree,
    episode: &ResolvedEpisode,
    series_id: foxden_core::ItemId,
    parent: &ScannedItem,
) -> ScannedItem {
    let mut item = context.new_item(
        ItemKind::Episode,
        tree.entry(&episode.path),
        &episode.path,
        &episode.name,
    );
    item.media_type = Some(MediaType::Video);
    item.links.parent_id = Some(parent.item.id);
    item.links.series_id = Some(series_id);
    if parent.item.kind == ItemKind::Season {
        item.links.season_id = Some(parent.item.id);
    }
    item.parent_index_number = episode.parent_index_number;
    item.index_number = episode.index_number;
    item.dates.premiere_date = episode
        .premiere_date
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .map(|time| DateTime::<Utc>::from_naive_utc_and_offset(time, Utc));
    item.episode = Some(EpisodeData {
        index_number_end: episode.index_number_end,
        ..EpisodeData::default()
    });
    item.file = Some(tree.file_data(&episode.path));
    item.images = artwork::episode_artwork(tree, &episode.path);
    let mut scanned = ScannedItem::new(item, parent.child_ancestors());
    scanned.nfo.clone_from(&episode.nfo);
    scanned
}

/// An owner whose image files are in its own folder.
pub(crate) const fn folder_owner(kind: ImageOwnerKind, path: &std::path::Path) -> ImageOwner<'_> {
    ImageOwner {
        kind,
        path,
        in_mixed_folder: false,
        season: None,
    }
}
