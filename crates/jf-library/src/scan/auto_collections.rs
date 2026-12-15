//! `gather_collections`: after scans, the movies of libraries with
//! `AutomaticallyAddToCollection` gathered into collections by their
//! collection name (NFO `<set>`), as Jellyfin's `CollectionPostScanTask`
//! does: added to the collection of that name, or to a new one when at
//! least two movies share the name. Movies are never taken out.

use std::collections::BTreeMap;

use jf_core::ItemId;
use jf_core::ItemKind;
use jf_core::MediaType;
use jf_db::Database;
use jf_db::ItemQuery;
use jf_db::ItemSortField;
use jf_db::SortDirection;
use jf_db::SortSpec;
use jf_db::TotalCount;

use crate::LibraryError;
use crate::RowLibrarySettings;
use crate::collection_items;

/// Fills the collections; how many gained movies or were made. `country`
/// is the server's, for the collections' ratings.
///
/// # Errors
/// The database fails.
pub async fn gather_collections(
    database: &Database,
    settings: &RowLibrarySettings<'_>,
    country: &str,
) -> Result<usize, LibraryError> {
    let named = named_movies(database).await?;
    if named.is_empty() {
        return Ok(0);
    }
    let query = ItemQuery {
        include_kinds: vec![ItemKind::BoxSet],
        total_count: TotalCount::Skip,
        ..ItemQuery::default()
    };
    let collections = database.items().query(&query).await?.items;
    let mut changed = 0;
    for (name, movies) in named {
        let existing = collections
            .iter()
            .find(|collection| collection.names.name == name);
        let collection = match existing {
            Some(collection) => collection.clone(),
            // A collection of one is not made.
            None if movies.len() < 2 => continue,
            None => collection_items::create_collection(database, settings, &name, false).await?,
        };
        let added =
            collection_items::add_to_collection(database, &collection, &movies, country).await?;
        if added || existing.is_none() {
            changed += 1;
        }
    }
    Ok(changed)
}

/// The movies of the libraries that gather collections, by collection
/// name, each list in sort name order.
async fn named_movies(database: &Database) -> Result<BTreeMap<String, Vec<ItemId>>, LibraryError> {
    let mut named: BTreeMap<String, Vec<ItemId>> = BTreeMap::new();
    for library in database.libraries().shared().await? {
        if !library.options.automatically_add_to_collection {
            continue;
        }
        let query = ItemQuery {
            include_kinds: vec![ItemKind::Movie],
            media_types: vec![MediaType::Video],
            ancestor_ids: vec![library.id],
            is_virtual: Some(false),
            sort: vec![SortSpec {
                field: ItemSortField::SortName,
                direction: SortDirection::Ascending,
            }],
            total_count: TotalCount::Skip,
            ..ItemQuery::default()
        };
        for movie in database.items().query(&query).await?.items {
            if let Some(name) = movie.collection_name() {
                let movies = named.entry(name.to_owned()).or_default();
                if !movies.contains(&movie.id) {
                    movies.push(movie.id);
                }
            }
        }
    }
    Ok(named)
}
