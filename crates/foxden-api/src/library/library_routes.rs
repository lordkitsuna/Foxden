//! `LibraryController` (`Jellyfin.Api/Controllers/LibraryController.cs`):
//! the library refresh, item counts, ancestors, the media folders and
//! their paths. Theme media, deletion, update reports and the available
//! options have their own modules.

use std::collections::HashMap;

use axum::extract::Path;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_db::ContentRestrictions;
use foxden_db::ItemQuery;
use foxden_db::ItemSortField;
use foxden_db::SortDirection;
use foxden_db::SortSpec;
use foxden_db::TotalCount;
use foxden_model::generated::objects::BaseItemDtoQueryResult;
use foxden_model::generated::objects::ItemCounts;
use uuid::Uuid;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::DefaultPolicy;
use crate::DtoOptions;
use crate::Negotiation;
use crate::QueryParams;
use crate::RequiresElevation;
use crate::items::item_list;
use crate::users::user_checks;

/// The `/Library` and `/Items` routes of this module.
pub const LIBRARY_ROUTES: &[ApiRoute] = &[
    ApiRoute::new(Method::POST, "/Library/Refresh", |filter| {
        routing::on(filter, refresh)
    }),
    ApiRoute::new(Method::GET, "/Items/{itemId}/CriticReviews", |filter| {
        routing::on(filter, critic_reviews)
    }),
    ApiRoute::new(Method::GET, "/Items/Counts", |filter| {
        routing::on(filter, item_counts)
    }),
    ApiRoute::new(Method::GET, "/Items/{itemId}/Ancestors", |filter| {
        routing::on(filter, ancestors)
    }),
    ApiRoute::new(Method::GET, "/Library/PhysicalPaths", |filter| {
        routing::on(filter, physical_paths)
    }),
    ApiRoute::new(Method::GET, "/Library/MediaFolders", |filter| {
        routing::on(filter, media_folders)
    }),
];

/// `POST /Library/Refresh`: scans every library and answers when done
/// (Jellyfin awaits `ValidateMediaLibrary`; scan errors are logged, not
/// returned). 204.
async fn refresh(_: Authorized<RequiresElevation>, State(state): State<AppState>) -> Response {
    state.scans.scan_and_wait().await;
    StatusCode::NO_CONTENT.into_response()
}

/// `GET /Items/{itemId}/CriticReviews` (obsolete): always empty.
async fn critic_reviews(
    _: Authorized<DefaultPolicy>,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    negotiation.json(&BaseItemDtoQueryResult::default())
}

/// `GET /Items/Counts?userId=&isFavorite=` (`GetItemCounts`): the items
/// of eight kinds the user can see, virtual ones left out; the other
/// counts stay 0, as in Jellyfin.
async fn item_counts(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let user = user_checks::query_user(&state, &authorized.auth.info, &params).await?;
    let is_favorite = params.optional::<bool>("isFavorite")?;
    let count = async |kind: ItemKind| -> Result<i32, ApiError> {
        let query = ItemQuery {
            user_id: user.as_ref().map(|user| user.id),
            restrictions: Some(ContentRestrictions::for_viewer(user.as_ref())),
            include_kinds: vec![kind],
            is_virtual: Some(false),
            is_favorite,
            limit: Some(0),
            ..ItemQuery::default()
        };
        let page = state.database.items().query(&query).await?;
        let total = page.total_record_count.unwrap_or(0);
        Ok(i32::try_from(total).unwrap_or(i32::MAX))
    };
    negotiation.json(&ItemCounts {
        album_count: count(ItemKind::MusicAlbum).await?,
        episode_count: count(ItemKind::Episode).await?,
        movie_count: count(ItemKind::Movie).await?,
        series_count: count(ItemKind::Series).await?,
        song_count: count(ItemKind::Audio).await?,
        music_video_count: count(ItemKind::MusicVideo).await?,
        box_set_count: count(ItemKind::BoxSet).await?,
        book_count: count(ItemKind::Book).await?,
        ..ItemCounts::default()
    })
}

/// `GET /Items/{itemId}/Ancestors?userId=` (`GetAncestors`): the item's
/// parents, nearest first. For a user the walk ends at their libraries
/// (Jellyfin's `TranslateParentItem` finds no library for the user root,
/// whose parent is the root folder); without one it goes up to the root.
async fn ancestors(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path(item_id): Path<Uuid>,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let user = user_checks::query_user(&state, &authorized.auth.info, &params).await?;
    let item = item_list::item_or_root(&state, user.as_ref(), item_id)
        .await?
        .ok_or(ApiError::Status(StatusCode::NOT_FOUND))?;
    // The stored ancestors in one query; the walk follows the parent
    // links through them, reading one only when the two disagree.
    let items = state.database.items();
    let ancestor_ids = items.ancestors(item.id).await?;
    let mut known: HashMap<ItemId, Item> = items
        .get_many(&ancestor_ids)
        .await?
        .into_iter()
        .map(|ancestor| (ancestor.id, ancestor))
        .collect();
    let mut parents = Vec::new();
    let mut next = item.links.parent_id;
    while let Some(parent_id) = next {
        let parent = match known.remove(&parent_id) {
            Some(parent) => Some(parent),
            None => item_list::item(&state, parent_id).await?,
        };
        let Some(parent) = parent else {
            break;
        };
        if user.is_some() && parent.kind == ItemKind::UserRootFolder {
            break;
        }
        next = parent.links.parent_id;
        parents.push(parent);
    }
    let options = DtoOptions::all_fields(authorized.auth.info.client.as_deref());
    let dtos = item_list::item_dtos(&state, &parents, &options, user.as_ref()).await?;
    negotiation.json(&dtos)
}

/// `GET /Library/PhysicalPaths` (`GetPhysicalPaths`): every shared
/// library's media folders.
async fn physical_paths(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let mut paths = Vec::new();
    for library in state.database.libraries().shared().await? {
        for info in library.options.path_infos {
            paths.push(info.path);
        }
    }
    negotiation.json(&paths)
}

/// `GET /Library/MediaFolders?isHidden=` (`GetMediaFolders`): the
/// enabled shared libraries and the root's own folders (the playlists
/// folder, hidden), by sort name.
async fn media_folders(
    authorized: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let is_hidden = params.optional::<bool>("isHidden")?;
    let query = ItemQuery {
        restrictions: Some(ContentRestrictions::for_viewer(None)),
        include_kinds: vec![ItemKind::CollectionFolder, ItemKind::PlaylistsFolder],
        sort: vec![SortSpec {
            field: ItemSortField::SortName,
            direction: SortDirection::Ascending,
        }],
        total_count: TotalCount::Skip,
        ..ItemQuery::default()
    };
    let libraries = state.database.libraries();
    let mut folders = Vec::new();
    for folder in state.database.items().query(&query).await?.items {
        let hidden = folder.kind == ItemKind::PlaylistsFolder;
        if is_hidden.is_some_and(|wanted| wanted != hidden) {
            continue;
        }
        if folder.kind == ItemKind::CollectionFolder {
            let enabled = libraries
                .get_shared(folder.id)
                .await?
                .is_some_and(|library| library.options.enabled);
            if !enabled {
                continue;
            }
        }
        folders.push(folder);
    }
    let options = DtoOptions::all_fields(authorized.auth.info.client.as_deref());
    let items = item_list::item_dtos(&state, &folders, &options, None).await?;
    negotiation.json(&BaseItemDtoQueryResult {
        start_index: 0,
        total_record_count: i32::try_from(items.len()).unwrap_or(i32::MAX),
        items,
    })
}
