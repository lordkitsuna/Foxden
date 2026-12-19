//! `FilterController`: what a client can filter a list by (the years,
//! genres, tags and official ratings of the items under a folder).

use axum::extract::State;
use axum::http::Method;
use axum::response::Response;
use axum::routing;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::MediaType;
use foxden_core::ordinal_ignore_case;
use foxden_db::ContentRestrictions;
use foxden_db::ItemQuery;
use foxden_db::ParentFilter;
use foxden_db::TotalCount;
use foxden_db::UsedBy;
use foxden_db::UserDetails;
use foxden_model::JfGuid;
use foxden_model::generated::enums::BaseItemKind;
use foxden_model::generated::objects::NameGuidPair;
use foxden_model::generated::objects::QueryFilters;
use foxden_model::generated::objects::QueryFiltersLegacy;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::DefaultPolicy;
use crate::Negotiation;
use crate::QueryParams;
use crate::items::item_list;
use crate::items::items_request;
use crate::users::user_checks;

/// The filter routes.
pub const FILTERS_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/Items/Filters",
        endpoint: |filter| routing::on(filter, get_query_filters_legacy),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Items/Filters2",
        endpoint: |filter| routing::on(filter, get_query_filters),
    },
];

/// Kinds whose filters Jellyfin takes from everywhere, not a parent.
const PARENTLESS_KINDS: [BaseItemKind; 4] = [
    BaseItemKind::BoxSet,
    BaseItemKind::Playlist,
    BaseItemKind::Trailer,
    BaseItemKind::Program,
];

/// `GET /Items/Filters` (`GetQueryFiltersLegacy`): the sorted years,
/// genres, tags and official ratings of the items under the parent (the
/// user root, or the root for an API key), all empty when the parent is
/// not a folder or a single collection/playlist/trailer/program kind is
/// asked for.
async fn get_query_filters_legacy(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let user = request_user(&state, &authorized, &params).await?;
    let include: Vec<BaseItemKind> = params.comma_list("includeItemTypes");
    let mut result = QueryFiltersLegacy {
        genres: Some(Vec::new()),
        official_ratings: Some(Vec::new()),
        tags: Some(Vec::new()),
        years: Some(Vec::new()),
    };
    if include.len() == 1 && PARENTLESS_KINDS.contains(&include[0]) {
        return negotiation.json(&result);
    }
    let parent = match items_request::optional_guid(&params, "parentId")? {
        Some(id) => item_list::parent(&state, user.as_ref(), ItemId::from_uuid(id)).await?,
        None if user.is_some() => item_list::root(&state, ItemKind::UserRootFolder).await?,
        None => item_list::root(&state, ItemKind::AggregateFolder).await?,
    };
    let Some(parent) = parent.filter(|parent| parent.is_folder) else {
        return negotiation.json(&result);
    };
    let query = ItemQuery {
        parent: Some(ParentFilter::Descendants(parent.id)),
        media_types: params
            .comma_list::<String>("mediaTypes")
            .iter()
            .filter_map(|name| items_request::named(MediaType::ALL, name, |kind| kind.as_str()))
            .collect(),
        ..visible_items(user.as_ref(), &include)
    };
    let repository = state.database.items();
    result.years = Some(repository.production_years(&query).await?);
    let genres = repository.distinct_values(&query, "Genre").await?;
    result.genres = Some(sorted_distinct(genres, |name| {
        ordinal_ignore_case::fold(&foxden_core::remove_diacritics(name))
    }));
    let tags = repository.distinct_values(&query, "Tag").await?;
    result.tags = Some(sorted_distinct(tags, ordinal_ignore_case::fold));
    let ratings = repository.official_ratings(&query).await?;
    result.official_ratings = Some(sorted_distinct(ratings, ordinal_ignore_case::fold));
    negotiation.json(&result)
}

/// `GET /Items/Filters2` (`GetQueryFilters`): the genre items (music
/// genres for a single music kind) used by the items under the parent
/// (recursively unless `recursive=false` under a plain folder), or by
/// everything the user may see; `Tags` is always empty, as in Jellyfin.
async fn get_query_filters(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let user = request_user(&state, &authorized, &params).await?;
    let include: Vec<BaseItemKind> = params.comma_list("includeItemTypes");
    let single = (include.len() == 1).then(|| include[0]);
    let parent = match items_request::optional_guid(&params, "parentId")? {
        Some(id) if !single.is_some_and(|kind| PARENTLESS_KINDS.contains(&kind)) => {
            item_list::parent(&state, user.as_ref(), ItemId::from_uuid(id)).await?
        }
        _ => None,
    };
    let mut items = visible_items(user.as_ref(), &include);
    if let Some(parent) = &parent {
        let recursive = params.optional_bool("recursive")?.unwrap_or(true)
            || matches!(parent.kind, ItemKind::CollectionFolder | ItemKind::UserView);
        items.parent = Some(if recursive {
            ParentFilter::Descendants(parent.id)
        } else {
            ParentFilter::Children(parent.id)
        });
    }
    let music = single.is_some_and(|kind| {
        matches!(
            kind,
            BaseItemKind::MusicAlbum
                | BaseItemKind::MusicVideo
                | BaseItemKind::MusicArtist
                | BaseItemKind::Audio
        )
    });
    let query = ItemQuery {
        include_kinds: vec![if music {
            ItemKind::MusicGenre
        } else {
            ItemKind::Genre
        }],
        total_count: TotalCount::Skip,
        used_by: Some(UsedBy {
            items: Box::new(items),
            value_kinds: vec!["Genre".to_owned()],
        }),
        ..ItemQuery::default()
    };
    let genres = state.database.items().query(&query).await?.items;
    let pairs = genres
        .into_iter()
        .map(|genre| NameGuidPair {
            id: JfGuid::from(genre.id.as_uuid()),
            name: Some(genre.names.name),
        })
        .collect();
    negotiation.json(&QueryFilters {
        genres: Some(pairs),
        tags: Some(Vec::new()),
    })
}

/// Items the user may see, of the kinds asked for.
fn visible_items(user: Option<&UserDetails>, include: &[BaseItemKind]) -> ItemQuery {
    ItemQuery {
        user_id: user.map(|user| user.id),
        restrictions: Some(ContentRestrictions::for_viewer(user)),
        include_kinds: items_request::kinds(include),
        total_count: TotalCount::Skip,
        ..ItemQuery::default()
    }
}

/// `values` sorted (.NET's culture order, as far as names need it) with
/// the first of each group of equal keys kept.
fn sorted_distinct(mut values: Vec<String>, key: impl Fn(&str) -> String) -> Vec<String> {
    values.sort_by(|left, right| user_checks::name_order(left, right));
    let mut seen = std::collections::HashSet::new();
    values.retain(|value| seen.insert(key(value)));
    values
}

/// The requested user (or the caller); none for an API key or an
/// unknown user.
async fn request_user(
    state: &AppState,
    authorized: &Authorized<DefaultPolicy>,
    params: &QueryParams,
) -> Result<Option<UserDetails>, ApiError> {
    let requested = items_request::optional_guid(params, "userId")?;
    let id = user_checks::request_user_id(&authorized.auth.info, requested)?;
    if id.is_nil() {
        return Ok(None);
    }
    user_checks::find_user(state, id).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinct_values_keep_the_first_in_order() {
        let values = vec![
            "drama".to_owned(),
            "Comedy".to_owned(),
            "Drama".to_owned(),
            "Café".to_owned(),
            "Cafe".to_owned(),
        ];
        let genres = sorted_distinct(values, |name| {
            ordinal_ignore_case::fold(&foxden_core::remove_diacritics(name))
        });
        assert_eq!(genres, ["Cafe", "Comedy", "drama"]);
    }
}
