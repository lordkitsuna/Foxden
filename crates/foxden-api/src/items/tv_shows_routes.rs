//! `TvShowsController` (`Jellyfin.Api/Controllers/TvShowsController.cs`):
//! a series' seasons and episodes (`Series.GetSeasons`, `GetEpisodes`,
//! `Season.GetEpisodes`).

use std::collections::HashMap;

use axum::extract::Path;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_db::ContentRestrictions;
use foxden_db::ItemLists;
use foxden_db::ItemQuery;
use foxden_db::ItemSortField;
use foxden_db::SortDirection;
use foxden_db::SortSpec;
use foxden_db::TotalCount;
use foxden_db::UserDetails;
use foxden_library::series::episode_order;
use foxden_model::generated::enums::ItemSortBy;
use foxden_model::generated::objects::BaseItemDtoQueryResult;
use uuid::Uuid;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::DefaultPolicy;
use crate::DtoOptions;
use crate::Negotiation;
use crate::QueryParams;
use crate::items::item_list;
use crate::items::items_request;
use crate::users::user_checks;

/// The season and episode routes.
pub const TV_SHOWS_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/Shows/{seriesId}/Seasons",
        endpoint: |filter| routing::on(filter, get_seasons),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Shows/{seriesId}/Episodes",
        endpoint: |filter| routing::on(filter, get_episodes),
    },
];

/// `GET /Shows/{seriesId}/Seasons` (`GetSeasons`): by sort name;
/// `isSpecialSeason` keeps or drops season 0. `adjacentTo` is accepted
/// and, as in Jellyfin, has no effect here.
async fn get_seasons(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path(series_id): Path<String>,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let series_id = user_checks::route_guid("seriesId", &series_id)?;
    let user = user_checks::query_user(&state, &authorized.auth.info, &params).await?;
    let series = match &user {
        Some(user) => item_list::visible_item(&state, user, ItemId::from_uuid(series_id)).await?,
        None => item_list::item(&state, ItemId::from_uuid(series_id)).await?,
    };
    let Some(series) = series.filter(|item| item.kind == ItemKind::Series) else {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    };
    let mut is_missing = params.optional_bool("isMissing")?;
    if user
        .as_ref()
        .is_some_and(|user| !user.display_missing_episodes)
    {
        is_missing = Some(false);
    }
    let options = DtoOptions::from_query(&params, authorized.auth.info.client.as_deref())?;
    let lists = options.item_lists();
    let mut seasons = seasons(&state, user.as_ref(), &series, is_missing, lists).await?;
    if let Some(special) = params.optional_bool("isSpecialSeason")? {
        seasons.retain(|season| (season.index_number == Some(0)) == special);
    }
    let items = item_list::item_dtos(&state, &seasons, &options, user.as_ref()).await?;
    negotiation.json(&BaseItemDtoQueryResult {
        start_index: 0,
        total_record_count: i32::try_from(items.len()).unwrap_or(i32::MAX),
        items,
    })
}

/// `GET /Shows/{seriesId}/Episodes` (`GetEpisodes`): a season's episodes
/// (by `seasonId`, or by `season` number) or the whole series', then
/// `isMissing`, `startItemId`, `adjacentTo`, random order and paging.
async fn get_episodes(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path(series_id): Path<String>,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let series_id = ItemId::from_uuid(user_checks::route_guid("seriesId", &series_id)?);
    let user = user_checks::query_user(&state, &authorized.auth.info, &params).await?;
    let include_missing = authorized.auth.info.is_api_key
        || user
            .as_ref()
            .is_some_and(|user| user.display_missing_episodes);
    let options = DtoOptions::from_query(&params, authorized.auth.info.client.as_deref())?;
    let lookup = EpisodeLookup {
        state: &state,
        user: user.as_ref(),
        include_missing,
        specials_in_seasons: state.config.server().display_specials_within_seasons,
        lists: options.item_lists(),
    };
    let episodes = match find_episodes(&lookup, series_id, &params).await? {
        Ok(episodes) => episodes,
        Err(text) => return user_checks::status_text(&negotiation, StatusCode::NOT_FOUND, &text),
    };
    let episodes = filter_episodes(episodes, &params)?;
    let start_index = params.optional::<i32>("startIndex")?;
    let limit = params.optional::<i32>("limit")?;
    let total = episodes.len();
    let page = items_request::page(episodes, start_index, limit);
    let items = item_list::item_dtos(&state, &page, &options, user.as_ref()).await?;
    negotiation.json(&BaseItemDtoQueryResult {
        start_index: start_index.unwrap_or(0),
        total_record_count: i32::try_from(total).unwrap_or(i32::MAX),
        items,
    })
}

/// What the episode lists depend on.
struct EpisodeLookup<'a> {
    state: &'a AppState,
    user: Option<&'a UserDetails>,
    include_missing: bool,
    /// `DisplaySpecialsWithinSeasons`.
    specials_in_seasons: bool,
    /// The lists the episodes are loaded with.
    lists: ItemLists,
}

/// The episodes asked for, or the text of a 404.
async fn find_episodes(
    lookup: &EpisodeLookup<'_>,
    series_id: ItemId,
    params: &QueryParams,
) -> Result<Result<Vec<Item>, String>, ApiError> {
    let state = lookup.state;
    // The season and series are only read (kinds, numbers, links), never
    // shown or saved: no lists.
    if let Some(season_id) = items_request::optional_guid(params, "seasonId")? {
        let season = item_list::basic_item(state, ItemId::from_uuid(season_id)).await?;
        let Some(season) = season.filter(|item| item.kind == ItemKind::Season) else {
            return Ok(Err(format!("No season exists with Id {season_id}")));
        };
        let series = match season.links.series_id {
            Some(id) => item_list::basic_item(state, id).await?,
            None => None,
        };
        return Ok(Ok(match series {
            Some(series) => season_list(lookup, &series, &season).await?,
            None => Vec::new(),
        }));
    }
    let series = item_list::basic_item(state, series_id).await?;
    let Some(series) = series.filter(|item| item.kind == ItemKind::Series) else {
        return Ok(Err("Series not found".to_owned()));
    };
    if let Some(number) = params.optional::<i32>("season")? {
        let is_missing = lookup
            .user
            .is_some_and(|user| !user.display_missing_episodes)
            .then_some(false);
        // Only to find the season: not shown.
        let seasons = seasons(state, lookup.user, &series, is_missing, ItemLists::BASIC).await?;
        return Ok(Ok(
            match seasons
                .iter()
                .find(|season| season.index_number == Some(number))
            {
                Some(season) => season_list(lookup, &series, season).await?,
                None => Vec::new(),
            },
        ));
    }
    Ok(Ok(series_list(lookup, &series).await?))
}

/// `series.GetEpisodes(user, options, user.DisplayMissingEpisodes)`.
///
/// # Errors
/// A query fails.
pub async fn user_series_episodes(
    state: &AppState,
    user: &UserDetails,
    series: &Item,
) -> Result<Vec<Item>, ApiError> {
    let lookup = EpisodeLookup {
        state,
        user: Some(user),
        include_missing: user.display_missing_episodes,
        specials_in_seasons: state.config.server().display_specials_within_seasons,
        lists: ItemLists::ALL,
    };
    series_list(&lookup, series).await
}

/// `Series.GetEpisodes`: each season's episodes in season order; a
/// special listed in both its aired season and the specials season stays
/// only in the later of the two.
async fn series_list(lookup: &EpisodeLookup<'_>, series: &Item) -> Result<Vec<Item>, ApiError> {
    let is_missing = (!lookup.include_missing).then_some(false);
    // Only to order the episodes: not shown.
    let seasons = seasons(
        lookup.state,
        lookup.user,
        series,
        is_missing,
        ItemLists::BASIC,
    )
    .await?;
    let episodes = series_episodes(lookup, series).await?;
    let mut ordered: Vec<&Item> = Vec::new();
    for season in &seasons {
        let mut in_season =
            episode_order::season_episodes(&episodes, season, lookup.specials_in_seasons);
        episode_order::sort_season_episodes(&mut in_season, season);
        ordered.extend(in_season);
    }
    let mut last: HashMap<ItemId, usize> = HashMap::with_capacity(ordered.len());
    for (index, episode) in ordered.iter().enumerate() {
        last.insert(episode.id, index);
    }
    let mut kept: Vec<Item> = Vec::with_capacity(last.len());
    for (index, episode) in ordered.iter().enumerate() {
        if last.get(&episode.id) == Some(&index) {
            kept.push((*episode).clone());
        }
    }
    Ok(kept)
}

/// `Season.GetEpisodes`: the series' episodes that belong to `season`,
/// in its order. The series' episodes are only read to choose (their
/// numbers and links), so they come without lists; the chosen ones are
/// then loaded with the lists asked for (2026-12-25 audit: a season of a
/// long series read every episode's credits).
async fn season_list(
    lookup: &EpisodeLookup<'_>,
    series: &Item,
    season: &Item,
) -> Result<Vec<Item>, ApiError> {
    let choosing = EpisodeLookup {
        lists: ItemLists::BASIC,
        ..*lookup
    };
    let episodes = series_episodes(&choosing, series).await?;
    let mut in_season =
        episode_order::season_episodes(&episodes, season, lookup.specials_in_seasons);
    episode_order::sort_season_episodes(&mut in_season, season);
    if lookup.lists == ItemLists::BASIC {
        return Ok(in_season.into_iter().cloned().collect());
    }
    let ids: Vec<ItemId> = in_season.iter().map(|episode| episode.id).collect();
    let loaded = lookup
        .state
        .database
        .items()
        .get_many_with(&ids, lookup.lists)
        .await?;
    let mut by_id: HashMap<ItemId, Item> = HashMap::with_capacity(loaded.len());
    for episode in loaded {
        by_id.insert(episode.id, episode);
    }
    let mut ordered = Vec::with_capacity(ids.len());
    for id in ids {
        // One removed since the first read is left out.
        if let Some(episode) = by_id.remove(&id) {
            ordered.push(episode);
        }
    }
    Ok(ordered)
}

/// The series' episodes the user may see, by sort name; missing ones only
/// when wanted.
async fn series_episodes(lookup: &EpisodeLookup<'_>, series: &Item) -> Result<Vec<Item>, ApiError> {
    let query = ItemQuery {
        include_kinds: vec![ItemKind::Episode],
        series_id: Some(series.id),
        is_virtual: (!lookup.include_missing).then_some(false),
        lists: lookup.lists,
        ..scoped_query(lookup.user)
    };
    Ok(lookup.state.database.items().query_items(&query).await?)
}

/// The series' seasons the user may see, by sort name, with `lists`.
async fn seasons(
    state: &AppState,
    user: Option<&UserDetails>,
    series: &Item,
    is_missing: Option<bool>,
    lists: ItemLists,
) -> Result<Vec<Item>, ApiError> {
    let query = ItemQuery {
        include_kinds: vec![ItemKind::Season],
        series_id: Some(series.id),
        is_virtual: is_missing,
        lists,
        ..scoped_query(user)
    };
    Ok(state.database.items().query_items(&query).await?)
}

/// A query by sort name, with the user's restrictions when there is one.
fn scoped_query(user: Option<&UserDetails>) -> ItemQuery {
    ItemQuery {
        user_id: user.map(|user| user.id),
        restrictions: Some(ContentRestrictions::for_viewer(user)),
        sort: vec![SortSpec {
            field: ItemSortField::SortName,
            direction: SortDirection::Ascending,
        }],
        total_count: TotalCount::Skip,
        ..ItemQuery::default()
    }
}

/// `isMissing`, `startItemId`, `adjacentTo` and `sortBy=Random`.
fn filter_episodes(mut episodes: Vec<Item>, params: &QueryParams) -> Result<Vec<Item>, ApiError> {
    if let Some(missing) = params.optional_bool("isMissing")? {
        episodes.retain(|episode| episode.is_virtual == missing);
    }
    if let Some(start) = items_request::optional_guid(params, "startItemId")? {
        let first = episodes
            .iter()
            .position(|episode| episode.id.as_uuid() == start)
            .unwrap_or(episodes.len());
        episodes.drain(..first);
    }
    if let Some(adjacent) =
        items_request::optional_guid(params, "adjacentTo")?.filter(|id| !id.is_nil())
    {
        episodes = adjacent_items(episodes, adjacent);
    }
    if params.optional_enum::<ItemSortBy>("sortBy") == Some(ItemSortBy::Random) {
        shuffle(&mut episodes);
    }
    Ok(episodes)
}

/// `UserViewBuilder.FilterForAdjacency`: the item with its neighbours.
/// An unknown item leaves the first one (Jellyfin's index -1).
pub fn adjacent_items(list: Vec<Item>, adjacent: Uuid) -> Vec<Item> {
    let index = list.iter().position(|item| item.id.as_uuid() == adjacent);
    let keep = |position: usize| match index {
        Some(index) => position + 1 == index || position == index || position == index + 1,
        None => position == 0,
    };
    list.into_iter()
        .enumerate()
        .filter(|(position, _)| keep(*position))
        .map(|(_, item)| item)
        .collect()
}

/// A Fisher-Yates shuffle on the OS random source.
pub fn shuffle(items: &mut [Item]) {
    for index in (1..items.len()).rev() {
        let mut bytes = [0u8; 8];
        getrandom::fill(&mut bytes).expect("the OS random source works");
        let bound = u64::try_from(index + 1).unwrap_or(u64::MAX);
        let pick = usize::try_from(u64::from_le_bytes(bytes) % bound).unwrap_or(0);
        items.swap(index, pick);
    }
}

#[cfg(test)]
mod tests {
    use foxden_core::PathCase;

    use super::*;

    fn items(count: usize) -> Vec<Item> {
        (0..count)
            .map(|index| {
                let path = format!("/x/{index}");
                let id = ItemId::from_key(ItemKind::Episode, &path, "/c", PathCase::Sensitive)
                    .expect("episode");
                Item::new(id, ItemKind::Episode, &index.to_string())
            })
            .collect()
    }

    fn names(items: &[Item]) -> Vec<String> {
        items.iter().map(|item| item.names.name.clone()).collect()
    }

    #[test]
    fn adjacency_keeps_neighbours() {
        let list = items(5);
        let middle = list[2].id.as_uuid();
        assert_eq!(
            names(&adjacent_items(list.clone(), middle)),
            ["1", "2", "3"]
        );
        let first = list[0].id.as_uuid();
        assert_eq!(names(&adjacent_items(list.clone(), first)), ["0", "1"]);
        assert_eq!(
            names(&adjacent_items(list, Uuid::new_v4())),
            ["0"],
            "unknown: the first"
        );
    }

    #[test]
    fn shuffling_keeps_every_item() {
        let mut list = items(20);
        shuffle(&mut list);
        let mut sorted = names(&list);
        sorted.sort_by_key(|name| name.parse::<u32>().expect("a number"));
        assert_eq!(sorted, names(&items(20)));
    }
}
