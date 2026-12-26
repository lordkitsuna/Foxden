//! `CollectionController`: making collections (box sets) and changing
//! their items (ADR 0016).

use std::collections::HashSet;

use axum::extract::Path;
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
use foxden_db::ItemQuery;
use foxden_db::TotalCount;
use foxden_library::RowLibrarySettings;
use foxden_library::build::SortSettings;
use foxden_model::JfGuid;
use foxden_model::generated::objects::CollectionCreationResult;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::CollectionManagement;
use crate::Negotiation;
use crate::QueryError;
use crate::QueryParams;
use crate::images::folder_image_refresh;
use crate::items::item_list;

/// The collection routes.
pub const COLLECTION_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::POST,
        path: "/Collections",
        endpoint: |filter| routing::on(filter, create_collection),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Collections/{collectionId}/Items",
        endpoint: |filter| routing::on(filter, add_items),
    },
    ApiRoute {
        method: Method::DELETE,
        path: "/Collections/{collectionId}/Items",
        endpoint: |filter| routing::on(filter, remove_items),
    },
];

/// `ArgumentException` (400).
const INVALID: ApiError = ApiError::Exception(StatusCode::BAD_REQUEST);

/// `POST /Collections?name=&ids=&isLocked=` (`CreateCollection`): the
/// collection's id. Jellyfin makes the collection before it checks the
/// ids and replaces a collection of the same name; here unknown ids fail
/// first and a collection of the same name gets the items added.
async fn create_collection(
    _authorized: Authorized<CollectionManagement>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let is_locked = params.optional_bool("isLocked")?.unwrap_or(false);
    let name = params
        .get("name")
        .filter(|name| !name.is_empty())
        .ok_or(INVALID)?;
    let ids = guid_list(&params, "ids")?;
    existing_items(&state, &ids).await?;
    let sort = sort_settings(&state);
    let settings = RowLibrarySettings {
        data_dir: &state.environment.paths.data_dir,
        path_case: state.config.item_path_case(),
        sort: &sort,
        now: Utc::now(),
    };
    let collection = foxden_library::create_collection(&state.database, &settings, name, is_locked)
        .await
        .map_err(|error| ApiError::Internal(error.to_string()))?;
    add(&state, &collection, &ids).await?;
    negotiation.json(&CollectionCreationResult {
        id: JfGuid::from(collection.id.as_uuid()),
    })
}

/// Ids as `new Guid(text)` reads them; a malformed one is 400 (Jellyfin:
/// 500).
fn guid_list(params: &QueryParams, name: &str) -> Result<Vec<ItemId>, ApiError> {
    let mut ids = Vec::new();
    for text in params.comma_list::<String>(name) {
        let id = text.parse::<JfGuid>().map_err(|_| {
            ApiError::from(QueryError {
                name: name.to_owned(),
                value: text.clone(),
            })
        })?;
        ids.push(ItemId::from_uuid(id.into_uuid()));
    }
    Ok(ids)
}

/// 400 unless every id names an item: one id-only query.
async fn existing_items(state: &AppState, ids: &[ItemId]) -> Result<(), ApiError> {
    if ids.is_empty() {
        return Ok(());
    }
    let query = ItemQuery {
        ids: ids.to_vec(),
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
    if ids.iter().any(|id| !found.contains(id)) {
        return Err(INVALID);
    }
    Ok(())
}

/// The server's sort-name settings.
pub fn sort_settings(state: &AppState) -> SortSettings {
    let server = state.config.server();
    SortSettings {
        remove_words: server.sort_remove_words.clone(),
        remove_characters: server.sort_remove_characters.clone(),
        replace_characters: server.sort_replace_characters.clone(),
    }
}

/// Appends the items not yet in the collection, the collection taking
/// their least restrictive rating.
async fn add(state: &AppState, collection: &Item, ids: &[ItemId]) -> Result<(), ApiError> {
    let country = state.config.server().metadata_country_code.clone();
    let added = foxden_library::add_to_collection(&state.database, collection, ids, &country)
        .await
        .map_err(|error| ApiError::Internal(error.to_string()))?;
    if added {
        folder_image_refresh::queue(state, collection.id);
    }
    Ok(())
}

/// The box set the route names; 400 otherwise (`ArgumentException`).
async fn collection(state: &AppState, raw_id: &str) -> Result<Item, ApiError> {
    let id = crate::users::user_checks::route_guid("collectionId", raw_id)?;
    let item = item_list::item(state, ItemId::from_uuid(id)).await?;
    item.filter(|item| item.kind == ItemKind::BoxSet)
        .ok_or(INVALID)
}

/// `POST /Collections/{collectionId}/Items?ids=` (`AddToCollection`):
/// every id must name an item (400); 204.
async fn add_items(
    _authorized: Authorized<CollectionManagement>,
    State(state): State<AppState>,
    Path(raw_id): Path<String>,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let ids = required_ids(&params)?;
    let collection = collection(&state, &raw_id).await?;
    existing_items(&state, &ids).await?;
    add(&state, &collection, &ids).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `DELETE /Collections/{collectionId}/Items?ids=` (`RemoveFromCollection`):
/// 204.
async fn remove_items(
    _authorized: Authorized<CollectionManagement>,
    State(state): State<AppState>,
    Path(raw_id): Path<String>,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let ids: HashSet<ItemId> = required_ids(&params)?.into_iter().collect();
    let collection = collection(&state, &raw_id).await?;
    let repository = state.database.linked_children();
    let mut children = repository.children(collection.id).await?;
    let before = children.len();
    children.retain(|child| !ids.contains(child));
    if children.len() < before {
        repository.set_children(collection.id, &children).await?;
        folder_image_refresh::queue(&state, collection.id);
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `[Required] Guid[] ids`: the comma list; none at all fails validation.
fn required_ids(params: &QueryParams) -> Result<Vec<ItemId>, ApiError> {
    let ids: Vec<ItemId> = params
        .comma_list::<JfGuid>("ids")
        .into_iter()
        .map(|id| ItemId::from_uuid(id.into_uuid()))
        .collect();
    if ids.is_empty() {
        return Err(ApiError::Validation(vec![(
            "ids".to_owned(),
            vec!["The ids field is required.".to_owned()],
        )]));
    }
    Ok(ids)
}
