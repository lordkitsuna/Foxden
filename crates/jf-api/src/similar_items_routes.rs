//! `LibraryController.GetSimilarItems`: random items of the same kind
//! sharing a genre (and a tag, when the item has tags), under six paths.

use axum::extract::Path;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing;
use jf_core::Item;
use jf_core::ItemId;
use jf_core::ItemKind;
use jf_db::ContentRestrictions;
use jf_db::ItemQuery;
use jf_db::ItemSortField;
use jf_db::SortDirection;
use jf_db::SortSpec;
use jf_db::TotalCount;
use jf_db::UserDetails;
use jf_db::ValueFilters;
use jf_model::generated::objects::BaseItemDtoQueryResult;
use uuid::Uuid;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::DefaultPolicy;
use crate::DtoOptions;
use crate::Negotiation;
use crate::QueryParams;
use crate::item_list;
use crate::items_request;
use crate::user_checks;

/// The six paths Jellyfin serves similar items under.
pub const SIMILAR_ITEMS_ROUTES: &[ApiRoute] = &[
    similar("/Artists/{itemId}/Similar"),
    similar("/Items/{itemId}/Similar"),
    similar("/Albums/{itemId}/Similar"),
    similar("/Shows/{itemId}/Similar"),
    similar("/Movies/{itemId}/Similar"),
    similar("/Trailers/{itemId}/Similar"),
];

const fn similar(path: &'static str) -> ApiRoute {
    ApiRoute {
        method: Method::GET,
        path,
        endpoint: |filter| routing::on(filter, get_similar_items),
    }
}

/// `GET /Items/{itemId}/Similar` (`GetSimilarItems`): up to `limit`
/// random items, not the item itself, of its kind (movies: movies, and
/// trailers when external content is suggested; series: series), having
/// one of its genres and, when it has tags, one of its tags; artists in
/// `excludeArtistIds` left out. Episodes and by-name items other than
/// artists have none. The total is the number returned.
///
/// Jellyfin also groups movies by their metadata key, which matters only
/// for several versions of one movie (ADR 0017: one item each here).
async fn get_similar_items(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path(item_id): Path<Uuid>,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let requested = items_request::optional_guid(&params, "userId")?;
    let user_id = user_checks::request_user_id(&authorized.auth.info, requested)?;
    let user = if user_id.is_nil() {
        None
    } else {
        user_checks::find_user(&state, user_id).await?
    };
    let item = base_item(&state, user.as_ref(), item_id)
        .await?
        .ok_or(ApiError::Status(StatusCode::NOT_FOUND))?;
    if item.kind == ItemKind::Episode
        || (is_by_name(item.kind) && item.kind != ItemKind::MusicArtist)
    {
        return negotiation.json(&BaseItemDtoQueryResult::default());
    }
    let options = DtoOptions::from_query(&params, authorized.auth.info.client.as_deref())?;
    let include_kinds = match item.kind {
        ItemKind::Movie | ItemKind::Trailer => {
            let mut kinds = vec![ItemKind::Movie];
            if state.config.server().enable_external_content_in_suggestions {
                kinds.push(ItemKind::Trailer);
            }
            kinds
        }
        kind => vec![kind],
    };
    let query = ItemQuery {
        user_id: user.as_ref().map(|user| user.id),
        restrictions: Some(ContentRestrictions::for_viewer(user.as_ref())),
        include_kinds,
        exclude_ids: vec![item.id],
        values: ValueFilters {
            genres: item.values.genres.clone(),
            tags: item.values.tags.clone(),
            exclude_artist_ids: items_request::guids(&params, "excludeArtistIds"),
            ..ValueFilters::default()
        },
        sort: vec![SortSpec {
            field: ItemSortField::Random,
            direction: SortDirection::Ascending,
        }],
        limit: params
            .optional::<i32>("limit")?
            .and_then(|limit| u32::try_from(limit).ok()),
        total_count: TotalCount::Skip,
        ..ItemQuery::default()
    };
    let items = state.database.items().query(&query).await?.items;
    let dtos = item_list::item_dtos(&state, &items, &options, user.as_ref()).await?;
    negotiation.json(&BaseItemDtoQueryResult {
        start_index: 0,
        total_record_count: i32::try_from(dtos.len()).unwrap_or(i32::MAX),
        items: dtos,
    })
}

/// The item asked for (the user's root folder, or the root, for the
/// empty id), if the user may see it.
async fn base_item(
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
        return item_list::root(state, kind).await;
    }
    let id = ItemId::from_uuid(id);
    match user {
        Some(user) => item_list::visible_item(state, user, id).await,
        None => item_list::item(state, id).await,
    }
}

/// Jellyfin's `IItemByName` kinds.
const fn is_by_name(kind: ItemKind) -> bool {
    matches!(
        kind,
        ItemKind::Genre
            | ItemKind::MusicGenre
            | ItemKind::MusicArtist
            | ItemKind::Person
            | ItemKind::Studio
            | ItemKind::Year
    )
}
