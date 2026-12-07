//! `CollectionController`: making collections (box sets) and changing
//! their items (ADR 0016).

use axum::extract::Path;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use chrono::Utc;
use jf_core::Item;
use jf_core::ItemId;
use jf_core::ItemKind;
use jf_core::PathCase;
use jf_core::SortInput;
use jf_core::SortOptions;
use jf_library::CollectionsSettings;
use jf_library::build::SortSettings;
use jf_model::JfGuid;
use jf_model::generated::objects::CollectionCreationResult;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::CollectionManagement;
use crate::Negotiation;
use crate::QueryError;
use crate::QueryParams;
use crate::item_list;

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
    let library = collections_library(&state).await?;
    let folder = library.options.path_infos[0].path.clone();
    let path = std::path::Path::new(&folder)
        .join(format!("{} [boxset]", jf_core::valid_file_name(name)))
        .to_string_lossy()
        .into_owned();
    let program_data = state.environment.paths.data_dir.to_string_lossy();
    let id = ItemId::from_key(ItemKind::BoxSet, &path, &program_data, path_case(&state))
        .expect("a box set has a .NET type and a path");
    let collection = match item_list::item(&state, id).await? {
        Some(existing) => existing,
        None => new_collection(&state, id, &path, name, is_locked, library.id).await?,
    };
    add(&state, &collection, &ids).await?;
    negotiation.json(&CollectionCreationResult {
        id: JfGuid::from(collection.id.as_uuid()),
    })
}

fn path_case(state: &AppState) -> PathCase {
    if state.config.server().enable_case_sensitive_item_ids {
        PathCase::Sensitive
    } else {
        PathCase::Insensitive
    }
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

/// The items, in order; 400 when one does not exist.
async fn existing_items(state: &AppState, ids: &[ItemId]) -> Result<Vec<Item>, ApiError> {
    let mut items = state.database.items().get_many(ids).await?;
    if ids.iter().any(|id| items.iter().all(|item| item.id != *id)) {
        return Err(INVALID);
    }
    item_list::sort_by_request(&mut items, ids);
    Ok(items)
}

async fn collections_library(state: &AppState) -> Result<jf_core::Library, ApiError> {
    let server = state.config.server();
    let sort = SortSettings {
        remove_words: server.sort_remove_words.clone(),
        remove_characters: server.sort_remove_characters.clone(),
        replace_characters: server.sort_replace_characters.clone(),
    };
    let settings = CollectionsSettings {
        data_dir: &state.environment.paths.data_dir,
        path_case: path_case(state),
        sort: &sort,
        now: Utc::now(),
    };
    jf_library::collections_library(&state.database, &settings)
        .await
        .map_err(|error| ApiError::Internal(error.to_string()))
}

/// Stores a new box set under the Collections library.
async fn new_collection(
    state: &AppState,
    id: ItemId,
    path: &str,
    name: &str,
    is_locked: bool,
    library: ItemId,
) -> Result<Item, ApiError> {
    let mut collection = Item::new(id, ItemKind::BoxSet, name);
    collection.path = Some(path.to_owned());
    collection.is_folder = true;
    collection.is_locked = is_locked;
    let now = Utc::now();
    collection.dates.date_created = now;
    collection.dates.date_modified = now;
    collection.links.parent_id = Some(library);
    collection.links.top_parent_id = Some(library);
    let server = state.config.server();
    let options = SortOptions {
        remove_words: &server.sort_remove_words,
        remove_characters: &server.sort_remove_characters,
        replace_characters: &server.sort_replace_characters,
    };
    let input = SortInput {
        kind: ItemKind::BoxSet,
        name,
        forced: None,
        parent_index_number: None,
        index_number: None,
    };
    collection.names.sort_name = jf_core::sort_name(&input, &options);
    collection.presentation_unique_key = Some(jf_core::base_presentation_key(id));
    let items = state.database.items();
    let mut ancestors = items.ancestors(library).await?;
    ancestors.insert(0, library);
    items.save(&collection).await?;
    items.set_ancestors(id, &ancestors).await?;
    Ok(collection)
}

/// Appends the items not yet in the collection; when any was added, the
/// collection takes its items' least restrictive rating
/// (`UpdateRatingToItems`).
async fn add(state: &AppState, collection: &Item, ids: &[ItemId]) -> Result<(), ApiError> {
    let repository = state.database.linked_children();
    let mut children = repository.children(collection.id).await?;
    let before = children.len();
    for id in ids {
        if !children.contains(id) {
            children.push(*id);
        }
    }
    if children.len() == before {
        return Ok(());
    }
    repository.set_children(collection.id, &children).await?;
    let items = state.database.items().get_many(&children).await?;
    let country = state.config.server().metadata_country_code.clone();
    let mut rated = collection.clone();
    if let Some((rating, score)) = least_restrictive(&items, &country) {
        rated.ratings.official_rating = Some(rating);
        rated.ratings.inherited_parental_rating_value = score.map(|score| score.score);
        rated.ratings.inherited_parental_rating_sub_value = score.and_then(|score| score.sub_score);
    }
    if rated != *collection {
        state.database.items().save(&rated).await?;
    }
    Ok(())
}

/// The lowest scored official rating among `items` (unscored ratings
/// last), with its score.
fn least_restrictive(
    items: &[Item],
    country: &str,
) -> Option<(String, Option<jf_core::localization::RatingScore>)> {
    let mut best: Option<(String, Option<jf_core::localization::RatingScore>)> = None;
    for rating in items
        .iter()
        .filter_map(|item| item.ratings.official_rating.as_deref())
    {
        if rating.is_empty() {
            continue;
        }
        let score = jf_core::parental_rating::score(rating, None, country);
        let key = |score: Option<jf_core::localization::RatingScore>| {
            score.map_or((1001, 1001), |score| {
                (score.score, score.sub_score.unwrap_or(0))
            })
        };
        let better = best
            .as_ref()
            .is_none_or(|(_, current)| key(score) < key(*current));
        if better {
            best = Some((rating.to_owned(), score));
        }
    }
    best
}

/// The box set the route names; 400 otherwise (`ArgumentException`).
async fn collection(state: &AppState, raw_id: &str) -> Result<Item, ApiError> {
    let id = crate::user_checks::route_guid("collectionId", raw_id)?;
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
    let ids = required_ids(&params)?;
    let collection = collection(&state, &raw_id).await?;
    let repository = state.database.linked_children();
    let mut children = repository.children(collection.id).await?;
    let before = children.len();
    children.retain(|child| !ids.contains(child));
    if children.len() < before {
        repository.set_children(collection.id, &children).await?;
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
