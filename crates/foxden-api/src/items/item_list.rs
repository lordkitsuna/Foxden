//! Item lookups and DTO lists shared by the item routes.
//!
//! Lookups that only decide something (visibility, a parent's id, a
//! root's id) read ids alone; those whose item is only read take
//! `ItemLists::BASIC`. Single items are read outside a snapshot
//! (`ItemRepository::query_items`): there is no total to agree with.

use std::collections::HashMap;
use std::collections::HashSet;

use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_db::ContentRestrictions;
use foxden_db::ItemLists;
use foxden_db::ItemQuery;
use foxden_db::TotalCount;
use foxden_db::UserDetails;
use foxden_model::generated::enums::CollectionType;
use foxden_model::generated::enums::ItemFields;
use foxden_model::generated::objects::BaseItemDto;
use uuid::Uuid;

use crate::ApiError;
use crate::AppState;
use crate::DtoOptions;
use crate::MediaBatch;
use crate::RelatedItems;
use crate::RequestAuth;
use crate::UserDataBatch;
use crate::dto::dto_fields::FieldSettings;
use crate::dto::item_dto;
use crate::dto::item_dto::DtoContext;
use crate::items::folders_view;
use crate::items::playlists_view;
use crate::users::user_checks;

/// The stored item `id`.
///
/// # Errors
/// The query fails.
pub async fn item(state: &AppState, id: ItemId) -> Result<Option<Item>, ApiError> {
    Ok(state.database.items().get_many(&[id]).await?.pop())
}

/// The stored item `id` with only its columns, side rows, images and
/// artists (`ItemLists::BASIC`): for reading its kind, names, links or
/// images, never for saving it whole.
///
/// # Errors
/// The query fails.
pub async fn basic_item(state: &AppState, id: ItemId) -> Result<Option<Item>, ApiError> {
    Ok(state
        .database
        .items()
        .get_many_with(&[id], ItemLists::BASIC)
        .await?
        .pop())
}

/// Whether an item `id` is stored: one statement, for ids alone.
async fn exists(state: &AppState, id: ItemId) -> Result<bool, ApiError> {
    let query = ItemQuery {
        ids: vec![id],
        total_count: TotalCount::Skip,
        ..ItemQuery::default()
    };
    Ok(!state.database.items().query_ids(&query).await?.is_empty())
}

/// The query for the root folder of `kind`.
fn root_query(kind: ItemKind, lists: ItemLists) -> ItemQuery {
    ItemQuery {
        include_kinds: vec![kind],
        limit: Some(1),
        total_count: TotalCount::Skip,
        lists,
        ..ItemQuery::default()
    }
}

/// The root folder of `kind` (`AggregateFolder` or `UserRootFolder`), once
/// a library has been scanned, with every list.
///
/// # Errors
/// The query fails.
pub async fn root(state: &AppState, kind: ItemKind) -> Result<Option<Item>, ApiError> {
    root_with(state, kind, ItemLists::ALL).await
}

/// [`root`] with only the lists `lists` asks for.
///
/// # Errors
/// The query fails.
pub async fn root_with(
    state: &AppState,
    kind: ItemKind,
    lists: ItemLists,
) -> Result<Option<Item>, ApiError> {
    let query = root_query(kind, lists);
    Ok(state.database.items().query_items(&query).await?.pop())
}

/// The id of [`root`]: one statement, for the routes that only filter
/// by it.
///
/// # Errors
/// The query fails.
pub async fn root_id(state: &AppState, kind: ItemKind) -> Result<Option<ItemId>, ApiError> {
    let query = root_query(kind, ItemLists::BASIC);
    Ok(state.database.items().query_ids(&query).await?.pop())
}

/// `BaseItem.IsVisible(user)`: the item passes the user's restrictions,
/// and a version's owner too (a version has no ratings or tags of its
/// own, ADR 0080). One id-only statement.
///
/// # Errors
/// The query fails.
pub async fn visible(state: &AppState, user: &UserDetails, item: &Item) -> Result<bool, ApiError> {
    let mut ids = vec![item.id];
    if item.is_version()
        && let Some(owner) = item.links.owner_id
    {
        ids.push(owner);
    }
    let query = ItemQuery {
        ids: ids.clone(),
        restrictions: Some(ContentRestrictions::for_user(user)),
        total_count: TotalCount::Skip,
        ..ItemQuery::default()
    };
    let found: HashSet<ItemId> = state
        .database
        .items()
        .query_ids(&query)
        .await?
        .into_iter()
        .collect();
    Ok(ids.iter().all(|id| found.contains(id)))
}

/// `LibraryManager.GetItemById(id, user)`: the item, if it exists and the
/// user may see it; the user root folder always.
///
/// # Errors
/// A query fails.
pub async fn visible_item(
    state: &AppState,
    user: &UserDetails,
    id: ItemId,
) -> Result<Option<Item>, ApiError> {
    visible_item_with(state, user, id, ItemLists::ALL).await
}

/// Whether `user` may see the item `id`, by [`visible_item`]'s rule (a
/// version's owner included), without loading its lists.
///
/// # Errors
/// A query fails.
pub async fn is_visible_id(
    state: &AppState,
    user: &UserDetails,
    id: ItemId,
) -> Result<bool, ApiError> {
    Ok(visible_item_with(state, user, id, ItemLists::BASIC)
        .await?
        .is_some())
}

/// [`visible_item`] with only the lists `lists` asks for.
async fn visible_item_with(
    state: &AppState,
    user: &UserDetails,
    id: ItemId,
    lists: ItemLists,
) -> Result<Option<Item>, ApiError> {
    let query = ItemQuery {
        ids: vec![id],
        restrictions: Some(ContentRestrictions::for_user(user)),
        total_count: TotalCount::Skip,
        lists,
        ..ItemQuery::default()
    };
    let repository = state.database.items();
    if let Some(found) = repository.query_items(&query).await?.pop() {
        return Ok(owner_visible(state, user, vec![found]).await?.pop());
    }
    let user_root = ItemQuery {
        ids: vec![id],
        include_kinds: vec![ItemKind::UserRootFolder],
        total_count: TotalCount::Skip,
        lists,
        ..ItemQuery::default()
    };
    Ok(repository.query_items(&user_root).await?.pop())
}

/// `items` without the versions whose owner `user` may not see: a
/// version has no ratings or tags of its own, so its owner's decide
/// (ADR 0080). One id-only statement, and none without versions.
async fn owner_visible(
    state: &AppState,
    user: &UserDetails,
    mut items: Vec<Item>,
) -> Result<Vec<Item>, ApiError> {
    let owners: Vec<ItemId> = items
        .iter()
        .filter(|item| item.is_version())
        .filter_map(|item| item.links.owner_id)
        .collect();
    if owners.is_empty() {
        return Ok(items);
    }
    let query = ItemQuery {
        ids: owners,
        restrictions: Some(ContentRestrictions::for_user(user)),
        total_count: TotalCount::Skip,
        ..ItemQuery::default()
    };
    let visible: HashSet<ItemId> = state
        .database
        .items()
        .query_ids(&query)
        .await?
        .into_iter()
        .collect();
    items.retain(|item| {
        !item.is_version()
            || item
                .links
                .owner_id
                .is_some_and(|owner| visible.contains(&owner))
    });
    Ok(items)
}

/// `visible_item` for many ids at once, by id, with the lists `lists`
/// asks for: a few queries whatever their number.
///
/// # Errors
/// A query fails.
pub async fn visible_items(
    state: &AppState,
    user: &UserDetails,
    ids: &[ItemId],
    lists: ItemLists,
) -> Result<HashMap<ItemId, Item>, ApiError> {
    if ids.is_empty() {
        // A query without ids would list everything.
        return Ok(HashMap::new());
    }
    let query = ItemQuery {
        ids: ids.to_vec(),
        restrictions: Some(ContentRestrictions::for_user(user)),
        total_count: TotalCount::Skip,
        lists,
        ..ItemQuery::default()
    };
    let repository = state.database.items();
    let items = repository.query_items(&query).await?;
    let mut found: HashMap<ItemId, Item> = owner_visible(state, user, items)
        .await?
        .into_iter()
        .map(|item| (item.id, item))
        .collect();
    let missing: Vec<ItemId> = ids
        .iter()
        .filter(|id| !found.contains_key(id))
        .copied()
        .collect();
    if !missing.is_empty() {
        let user_root = ItemQuery {
            ids: missing,
            include_kinds: vec![ItemKind::UserRootFolder],
            total_count: TotalCount::Skip,
            lists,
            ..ItemQuery::default()
        };
        for hidden in repository.query_items(&user_root).await? {
            found.insert(hidden.id, hidden);
        }
    }
    Ok(found)
}

/// The item asked for (the user's root folder, or the root, for the
/// empty id), if `user` may see it; without a user (an API key), any
/// item but those of the users' own libraries.
///
/// # Errors
/// A query fails.
pub async fn item_or_root(
    state: &AppState,
    user: Option<&UserDetails>,
    id: Uuid,
) -> Result<Option<Item>, ApiError> {
    if id.is_nil() {
        let kind = if user.is_some() {
            ItemKind::UserRootFolder
        } else {
            ItemKind::AggregateFolder
        };
        return root(state, kind).await;
    }
    let id = ItemId::from_uuid(id);
    match user {
        Some(user) => visible_item(state, user, id).await,
        None => public_item(state, id, ItemLists::ALL).await,
    }
}

/// The item, unless it is in a library a user owns: what a caller
/// without a user may see (`ContentRestrictions::for_viewer(None)`),
/// with the lists `lists` asks for.
async fn public_item(
    state: &AppState,
    id: ItemId,
    lists: ItemLists,
) -> Result<Option<Item>, ApiError> {
    let query = ItemQuery {
        ids: vec![id],
        restrictions: Some(ContentRestrictions::for_viewer(None)),
        total_count: TotalCount::Skip,
        lists,
        ..ItemQuery::default()
    };
    Ok(state.database.items().query_items(&query).await?.pop())
}

/// Who asks, for the routes anyone may call.
enum Viewer {
    User(Box<UserDetails>),
    /// An API key: the server's administrator.
    ApiKey,
    /// No credentials, or a token whose user is gone.
    Anonymous,
}

async fn viewer(state: &AppState, auth: &RequestAuth) -> Result<Viewer, ApiError> {
    let Some(principal) = auth.principal() else {
        return Ok(Viewer::Anonymous);
    };
    let Some(user_id) = principal.user_id else {
        return Ok(Viewer::ApiKey);
    };
    Ok(user_checks::find_user(state, user_id)
        .await?
        .map_or(Viewer::Anonymous, |user| Viewer::User(Box::new(user))))
}

/// `visible_item`, or `user`'s playlists view or the Folders view, which
/// are never stored: for the routes that only read an item (views take
/// no writes).
///
/// # Errors
/// A query fails.
pub async fn visible_item_or_view(
    state: &AppState,
    user: &UserDetails,
    id: ItemId,
) -> Result<Option<Item>, ApiError> {
    visible_item_or_view_with(state, user, id, ItemLists::ALL).await
}

/// [`visible_item_or_view`] with only the lists `lists` asks for.
async fn visible_item_or_view_with(
    state: &AppState,
    user: &UserDetails,
    id: ItemId,
    lists: ItemLists,
) -> Result<Option<Item>, ApiError> {
    if let Some(found) = visible_item_with(state, user, id, lists).await? {
        return Ok(Some(found));
    }
    if folders_view::is_view(state, id) {
        return folders_view::view(state).await;
    }
    let folder = playlists_view::folder_of(state, user.id, id).await?;
    Ok(folder.map(|folder| playlists_view::view(state, user.id, &folder)))
}

/// `visible_to_request` with `visible_item_or_view`, for the image
/// routes: the item with only its columns, images and artists
/// (`ItemLists::BASIC`), as serving an image reads its images, name,
/// path and owner and saves nothing but its images
/// (`ItemRepository::save_images`).
///
/// Without a user, any stored item, as Jellyfin's
/// `GetItemById(itemId, Guid.Empty)`: `<img>` requests carry no token,
/// so the pictures of a library a user owns (their subscriptions) are
/// served to them too. Only the images: listing, details and playback
/// stay the owner's.
///
/// # Errors
/// A query fails.
pub async fn visible_to_request_or_view(
    state: &AppState,
    auth: &RequestAuth,
    id: ItemId,
) -> Result<Option<Item>, ApiError> {
    match viewer(state, auth).await? {
        Viewer::User(user) => visible_item_or_view_with(state, &user, id, ItemLists::BASIC).await,
        Viewer::ApiKey | Viewer::Anonymous => basic_item(state, id).await,
    }
}

/// A `parentId`'s item: the stored item, else, for `user`, the playlists
/// folder when the id is their playlists view (`UserView`'s
/// `GetIdsForAncestorQuery`) and the user root folder when it is the
/// Folders view. Loaded with `ItemLists::BASIC`: for filtering by, never
/// for saving.
///
/// # Errors
/// A query fails.
pub async fn parent(
    state: &AppState,
    user: Option<&UserDetails>,
    id: ItemId,
) -> Result<Option<Item>, ApiError> {
    if let Some(found) = basic_item(state, id).await? {
        return Ok(Some(found));
    }
    match user {
        Some(_) if folders_view::is_view(state, id) => {
            root_with(state, ItemKind::UserRootFolder, ItemLists::BASIC).await
        }
        Some(user) => playlists_view::folder_of(state, user.id, id).await,
        None => Ok(None),
    }
}

/// [`parent`]'s id, without loading it: `id` itself when stored (one
/// statement), else what the views stand for.
///
/// # Errors
/// A query fails.
pub async fn parent_id(
    state: &AppState,
    user: Option<&UserDetails>,
    id: ItemId,
) -> Result<Option<ItemId>, ApiError> {
    if exists(state, id).await? {
        return Ok(Some(id));
    }
    match user {
        Some(_) if folders_view::is_view(state, id) => {
            root_id(state, ItemKind::UserRootFolder).await
        }
        Some(user) => Ok(playlists_view::folder_of(state, user.id, id)
            .await?
            .map(|folder| folder.id)),
        None => Ok(None),
    }
}

/// `parent`'s id, or `id` when it names nothing: for routes that filter by
/// ancestor without loading the parent.
///
/// # Errors
/// A query fails.
pub async fn ancestor_id(
    state: &AppState,
    user: Option<&UserDetails>,
    id: Option<ItemId>,
) -> Result<Option<ItemId>, ApiError> {
    let Some(id) = id else {
        return Ok(None);
    };
    Ok(Some(parent_id(state, user, id).await?.unwrap_or(id)))
}

/// The item, if it exists and the caller may see it: for anonymous
/// routes. Without credentials, items of libraries a user owns are
/// hidden, as everywhere else; an API key sees everything.
///
/// # Errors
/// A query fails.
pub async fn visible_to_request(
    state: &AppState,
    auth: &RequestAuth,
    id: ItemId,
) -> Result<Option<Item>, ApiError> {
    match viewer(state, auth).await? {
        Viewer::User(user) => visible_item(state, &user, id).await,
        Viewer::ApiKey => item(state, id).await,
        Viewer::Anonymous => public_item(state, id, ItemLists::ALL).await,
    }
}

/// Orders `items` as `ids` lists them (`SortItemsByRequest`); items not
/// listed go last.
pub fn sort_by_request(items: &mut [Item], ids: &[ItemId]) {
    let mut positions = HashMap::with_capacity(ids.len());
    for (position, id) in ids.iter().enumerate() {
        positions.entry(*id).or_insert(position);
    }
    items.sort_by_key(|item| positions.get(&item.id).copied().unwrap_or(usize::MAX));
}

/// Each library's collection type (mixed libraries have none).
///
/// # Errors
/// The query fails.
pub async fn collection_types(
    state: &AppState,
) -> Result<HashMap<ItemId, CollectionType>, ApiError> {
    let mut types = HashMap::new();
    for library in state.database.libraries().all().await? {
        let collection_type = library
            .library_type
            .and_then(|library_type| library_type.as_str().parse::<CollectionType>().ok());
        if let Some(collection_type) = collection_type {
            types.insert(library.id, collection_type);
        }
    }
    let playlists = crate::items::playlist_routes::playlists_folder_id(state);
    types.insert(playlists, CollectionType::Playlists);
    Ok(types)
}

/// The DTOs of `items`, in order.
///
/// # Errors
/// A query fails.
pub async fn item_dtos(
    state: &AppState,
    items: &[Item],
    options: &DtoOptions,
    user: Option<&UserDetails>,
) -> Result<Vec<BaseItemDto>, ApiError> {
    let mut collection_types = if items
        .iter()
        .any(|item| item.kind == ItemKind::CollectionFolder)
    {
        collection_types(state).await?
    } else {
        HashMap::new()
    };
    // The views made here: the Folders view and users' playlists views.
    let folders = folders_view::view_id(state);
    for item in items {
        if item.kind == ItemKind::UserView {
            let collection_type = if item.id == folders {
                CollectionType::Folders
            } else {
                CollectionType::Playlists
            };
            collection_types.insert(item.id, collection_type);
        }
    }
    let related = RelatedItems::load(&state.database, items, options).await?;
    let batch = match user {
        Some(user) => Some(UserDataBatch::load(state, user, items, options).await?),
        None => None,
    };
    let media = if MediaBatch::wanted(options) {
        // The user's data for the page, when `UserDataBatch` read it.
        let known = batch
            .as_ref()
            .filter(|_| options.enable_user_data)
            .map(UserDataBatch::stored);
        let mut media = MediaBatch::load_with(state, items, user, known).await?;
        if options.contains_field(ItemFields::Trickplay) {
            media.load_trickplay(state, items).await?;
        }
        Some(media)
    } else {
        None
    };
    let server = state.config.server();
    let by_name_case = state.config.by_name_path_case();
    let context = DtoContext {
        options,
        server_id: &state.identity.id,
        collection_types: &collection_types,
        fields: FieldSettings {
            data_dir: &state.environment.paths.data_dir,
            by_name_case,
            path_substitutions: &server.path_substitutions,
        },
        related: &related,
        user: batch.as_ref(),
        media: media.as_ref(),
    };
    Ok(items
        .iter()
        .map(|item| item_dto::base_item_dto(item, &context))
        .collect())
}
