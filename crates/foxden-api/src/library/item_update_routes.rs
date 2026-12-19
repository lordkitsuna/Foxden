//! `ItemUpdateController`: the metadata editor's save,
//! `POST /Items/{itemId}` (`UpdateItem`), its options
//! (`GET /Items/{itemId}/MetadataEditor`) and the content type override
//! (`POST /Items/{itemId}/ContentType`). The database and the server
//! configuration are written, never the media folders (ADR 0018); see
//! `item_update` and `metadata_editor`.

use axum::extract::Path as RoutePath;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use chrono::Utc;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::MetadataRefreshMode;
use foxden_core::PathCase;
use foxden_core::RefreshOptions;
use foxden_core::SortOptions;
use foxden_db::ItemQuery;
use foxden_db::ParentFilter;
use foxden_db::TotalCount;
use foxden_library::build::RefreshScope;
use foxden_model::generated::objects::BaseItemDto;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::JsonBody;
use crate::JsonBodyRejection;
use crate::Negotiation;
use crate::QueryParams;
use crate::RequiresElevation;
use crate::events::server_events;
use crate::items::item_list;
use crate::library::item_update;
use crate::library::item_update::ChildCascade;
use crate::library::item_update::EditContext;
use crate::library::item_update::TagChange;
use crate::library::metadata_editor;
use crate::users::user_checks;

/// The item update routes.
pub const ITEM_UPDATE_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::POST,
        path: "/Items/{itemId}",
        endpoint: |filter| routing::on(filter, update_item),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Items/{itemId}/MetadataEditor",
        endpoint: |filter| routing::on(filter, metadata_editor_info),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Items/{itemId}/ContentType",
        endpoint: |filter| routing::on(filter, update_content_type),
    },
];

/// The item a request names, if the caller may see it; else a 404.
async fn edited_item(
    state: &AppState,
    authorized: &Authorized<RequiresElevation>,
    raw_id: &str,
) -> Result<Item, ApiError> {
    let id = ItemId::from_uuid(user_checks::route_guid("itemId", raw_id)?);
    item_list::visible_to_request(state, &authorized.auth, id)
        .await?
        .ok_or(ApiError::Status(StatusCode::NOT_FOUND))
}

/// `GET /Items/{itemId}/MetadataEditor` (`GetMetadataEditorInfo`).
async fn metadata_editor_info(
    authorized: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    RoutePath(raw_id): RoutePath<String>,
) -> Result<Response, ApiError> {
    let item = edited_item(&state, &authorized, &raw_id).await?;
    negotiation.json(&metadata_editor::editor_info(&state, &item).await?)
}

/// `POST /Items/{itemId}/ContentType?contentType=` (`UpdateItemContentType`).
async fn update_content_type(
    authorized: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    params: QueryParams,
    RoutePath(raw_id): RoutePath<String>,
) -> Result<Response, ApiError> {
    let item = edited_item(&state, &authorized, &raw_id).await?;
    let mut config = (*state.config.server()).clone();
    metadata_editor::set_content_type(&mut config, &item, params.get("contentType"));
    state
        .config
        .save_server(config)
        .map_err(|error| ApiError::Internal(format!("saving the configuration: {error}")))?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// What the edit changes that has consequences beyond the item.
struct Before {
    tags: Vec<String>,
    is_locked: bool,
    display_order: Option<String>,
}

/// `POST /Items/{itemId}` (`UpdateItem`).
async fn update_item(
    authorized: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    RoutePath(raw_id): RoutePath<String>,
    body: Result<JsonBody<BaseItemDto>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let id = ItemId::from_uuid(user_checks::route_guid("itemId", &raw_id)?);
    let JsonBody(dto) = body.map_err(|rejection| rejection.for_parameter("request"))?;
    let Some(mut item) = item_list::visible_to_request(&state, &authorized.auth, id).await? else {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    };
    let status = if item.kind == ItemKind::Series {
        item_update::series_status(&dto)?
    } else {
        None
    };
    let before = Before {
        tags: item.values.tags.clone(),
        is_locked: item.is_locked,
        display_order: item
            .series
            .as_ref()
            .and_then(|series| series.display_order.clone()),
    };
    let server = state.config.server();
    let context = EditContext {
        data_dir: &state.environment.paths.data_dir,
        person_case: if server.enable_normalized_item_by_name_ids {
            PathCase::Insensitive
        } else {
            PathCase::Sensitive
        },
        sort: SortOptions {
            remove_words: &server.sort_remove_words,
            remove_characters: &server.sort_remove_characters,
            replace_characters: &server.sort_replace_characters,
        },
    };
    item_update::apply_edit(&mut item, &dto, status, &context);
    let country = &server.metadata_country_code;
    save_rated(&state, &mut item, country).await?;
    cascade_to_children(&state, &item, &before.tags, country).await?;
    if before.is_locked != item.is_locked && item.is_folder {
        lock_descendants(&state, &item).await?;
    }
    queue_display_order_refresh(&state, &item, before.display_order.as_deref());
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `OnMetadataChanged` and the save (`DateLastSaved` now).
async fn save_rated(state: &AppState, item: &mut Item, country: &str) -> Result<(), ApiError> {
    let parents = display_parents(state, item).await?;
    let parents: Vec<&Item> = parents.iter().collect();
    foxden_library::build::assign_parental_rating(item, &parents, country);
    item.dates.date_last_saved = Some(Utc::now());
    state.database.items().save(item).await?;
    server_events::item_updated(state, item);
    Ok(())
}

/// The item's display parents from the database, nearest first.
async fn display_parents(state: &AppState, item: &Item) -> Result<Vec<Item>, ApiError> {
    let items = state.database.items();
    let mut parents: Vec<Item> = Vec::new();
    let mut next = foxden_library::build::display_parent(item);
    while let Some(id) = next {
        if id == item.id || parents.iter().any(|parent| parent.id == id) {
            break;
        }
        let Some(parent) = items.get(id).await? else {
            break;
        };
        next = foxden_library::build::display_parent(&parent);
        parents.push(parent);
    }
    Ok(parents)
}

/// A series' seasons and their episodes, a season's episodes or an
/// album's tracks take the edit's ratings and tag changes.
async fn cascade_to_children(
    state: &AppState,
    item: &Item,
    tags_before: &[String],
    country: &str,
) -> Result<(), ApiError> {
    let tags = TagChange::new(tags_before, &item.values.tags);
    let cascade = ChildCascade {
        official_rating: item.ratings.official_rating.as_deref(),
        custom_rating: item.ratings.custom_rating.as_deref(),
        tags: &tags,
    };
    let (kind, grandchildren) = match item.kind {
        ItemKind::Series => (Some(ItemKind::Season), Some(ItemKind::Episode)),
        ItemKind::Season => (Some(ItemKind::Episode), None),
        ItemKind::MusicAlbum => (None, None),
        _ => return Ok(()),
    };
    for mut child in children(state, item.id, kind).await? {
        cascade.apply(&mut child);
        save_rated(state, &mut child, country).await?;
        if let Some(kind) = grandchildren {
            for mut grandchild in children(state, child.id, Some(kind)).await? {
                cascade.apply(&mut grandchild);
                save_rated(state, &mut grandchild, country).await?;
            }
        }
    }
    Ok(())
}

/// The direct children of `parent`, of `kind` when given (`Children`).
async fn children(
    state: &AppState,
    parent: ItemId,
    kind: Option<ItemKind>,
) -> Result<Vec<Item>, ApiError> {
    let query = ItemQuery {
        parent: Some(ParentFilter::Children(parent)),
        include_kinds: kind.into_iter().collect(),
        total_count: TotalCount::Skip,
        ..ItemQuery::default()
    };
    Ok(state.database.items().query(&query).await?.items)
}

/// `LockData` changed on a folder: every item below it takes the lock.
async fn lock_descendants(state: &AppState, folder: &Item) -> Result<(), ApiError> {
    let query = ItemQuery {
        parent: Some(ParentFilter::Descendants(folder.id)),
        total_count: TotalCount::Skip,
        ..ItemQuery::default()
    };
    let items = state.database.items();
    let mut descendants = items.query(&query).await?.items;
    let now = Utc::now();
    for descendant in &mut descendants {
        descendant.is_locked = folder.is_locked;
        descendant.dates.date_last_saved = Some(now);
    }
    items.save_many(&descendants).await?;
    Ok(())
}

/// A series whose display order changed is refreshed with its metadata
/// replaced, to renumber its episodes.
fn queue_display_order_refresh(state: &AppState, item: &Item, before: Option<&str>) {
    if item.kind != ItemKind::Series {
        return;
    }
    let after = item
        .series
        .as_ref()
        .and_then(|series| series.display_order.as_deref());
    if before
        .unwrap_or_default()
        .eq_ignore_ascii_case(after.unwrap_or_default())
    {
        return;
    }
    state.scans.request_refresh(RefreshScope {
        root: item.id,
        options: RefreshOptions {
            metadata: MetadataRefreshMode::FullRefresh,
            images: MetadataRefreshMode::FullRefresh,
            replace_all_metadata: true,
            replace_all_images: false,
        },
    });
}
