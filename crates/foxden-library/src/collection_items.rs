//! Collections (box sets) made and filled, as `CollectionManager`'s
//! `CreateCollectionAsync` and `AddToCollectionAsync`: for the
//! collection routes and for the automatic collections after scans.

use std::path::Path;

use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::SortInput;
use foxden_core::SortOptions;
use foxden_db::Database;

use crate::LibraryError;
use crate::RowLibrarySettings;
use crate::build;
use crate::collections_library;

/// The collection named `name` in the Collections library (made with it
/// when there is none): `<name> [boxset]` there. An existing one is
/// returned as it is.
///
/// # Errors
/// The database fails.
///
/// # Panics
/// Never: a box set always has a type name and a path for its id.
pub async fn create_collection(
    database: &Database,
    settings: &RowLibrarySettings<'_>,
    name: &str,
    is_locked: bool,
) -> Result<Item, LibraryError> {
    let library = collections_library::collections_library(database, settings).await?;
    let folder = library
        .options
        .path_infos
        .first()
        .map(|info| info.path.clone())
        .unwrap_or_default();
    let path = Path::new(&folder)
        .join(format!("{} [boxset]", foxden_core::valid_file_name(name)))
        .to_string_lossy()
        .into_owned();
    let program_data = settings.data_dir.to_string_lossy();
    let id = ItemId::from_key(ItemKind::BoxSet, &path, &program_data, settings.path_case)
        .expect("a box set has a .NET type and a path");
    let items = database.items();
    if let Some(existing) = items.get(id).await? {
        return Ok(existing);
    }
    let mut collection = Item::new(id, ItemKind::BoxSet, name);
    collection.path = Some(path);
    collection.is_folder = true;
    collection.is_locked = is_locked;
    collection.dates.date_created = settings.now;
    collection.dates.date_modified = settings.now;
    collection.links.parent_id = Some(library.id);
    collection.links.top_parent_id = Some(library.id);
    let sort = settings.sort;
    let options = SortOptions {
        remove_words: &sort.remove_words,
        remove_characters: &sort.remove_characters,
        replace_characters: &sort.replace_characters,
    };
    let input = SortInput {
        kind: ItemKind::BoxSet,
        name,
        forced: None,
        parent_index_number: None,
        index_number: None,
    };
    collection.names.sort_name = foxden_core::sort_name(&input, &options);
    collection.presentation_unique_key = Some(foxden_core::base_presentation_key(id));
    let mut ancestors = items.ancestors(library.id).await?;
    ancestors.insert(0, library.id);
    items.save(&collection).await?;
    items.set_ancestors(id, &ancestors).await?;
    Ok(collection)
}

/// Appends the items not yet in `collection`; when any was added, the
/// collection takes its items' least restrictive rating
/// (`UpdateRatingToItems`, by the server's `country`). Whether any was
/// added.
///
/// # Errors
/// The database fails.
pub async fn add_to_collection(
    database: &Database,
    collection: &Item,
    ids: &[ItemId],
    country: &str,
) -> Result<bool, LibraryError> {
    let repository = database.linked_children();
    let mut children = repository.children(collection.id).await?;
    let before = children.len();
    for id in ids {
        if !children.contains(id) {
            children.push(*id);
        }
    }
    if children.len() == before {
        return Ok(false);
    }
    repository.set_children(collection.id, &children).await?;
    let items = database.items().get_many(&children).await?;
    let mut rated = collection.clone();
    if let Some((rating, score)) = build::least_restrictive_rating(&items, country) {
        rated.ratings.official_rating = Some(rating);
        rated.ratings.inherited_parental_rating_value = score.map(|score| score.score);
        rated.ratings.inherited_parental_rating_sub_value = score.and_then(|score| score.sub_score);
    }
    if rated != *collection {
        database.items().save(&rated).await?;
    }
    Ok(true)
}
