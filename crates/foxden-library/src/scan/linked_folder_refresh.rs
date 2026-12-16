//! After scans, collections and playlists take values from their linked
//! children (`build::apply_to_linked`: Jellyfin's `BoxSetMetadataService`
//! and `PlaylistMetadataService`). Only changed folders are written.

use std::collections::HashMap;

use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_db::Database;
use foxden_db::ItemQuery;
use foxden_db::TotalCount;

use crate::build;
use crate::library_error::LibraryError;

/// Updates every collection and playlist from its linked children, rating
/// in `country`'s system; returns how many changed.
///
/// # Errors
/// A query or save fails.
pub async fn refresh_linked_folders(
    database: &Database,
    country: &str,
) -> Result<usize, LibraryError> {
    let items = database.items();
    let query = ItemQuery {
        include_kinds: vec![ItemKind::BoxSet, ItemKind::Playlist],
        total_count: TotalCount::Skip,
        ..ItemQuery::default()
    };
    let folders = items.query(&query).await?.items;
    if folders.is_empty() {
        return Ok(0);
    }
    let folder_ids: Vec<ItemId> = folders.iter().map(|folder| folder.id).collect();
    let links = database.linked_children().links(&folder_ids).await?;
    let mut child_ids: Vec<ItemId> = links.iter().map(|link| link.child).collect();
    child_ids.sort_unstable_by_key(|id| id.as_uuid());
    child_ids.dedup();
    let children: HashMap<ItemId, Item> = items
        .get_many(&child_ids)
        .await?
        .into_iter()
        .map(|child| (child.id, child))
        .collect();
    let mut changed = Vec::new();
    for folder in folders {
        let mut linked: Vec<&Item> = Vec::new();
        for link in links.iter().filter(|link| link.parent == folder.id) {
            linked.extend(children.get(&link.child));
        }
        let mut updated = folder.clone();
        build::apply_to_linked(&mut updated, &linked, country);
        if updated != folder {
            changed.push(updated);
        }
    }
    if !changed.is_empty() {
        items.save_many(&changed).await?;
    }
    Ok(changed.len())
}
