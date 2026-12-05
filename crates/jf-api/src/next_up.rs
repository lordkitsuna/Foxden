//! `TVSeriesManager.GetNextUp`: for each series a user is watching, the
//! episode to play next.

use chrono::DateTime;
use chrono::Utc;
use jf_core::Item;
use jf_core::ItemId;
use jf_core::ItemKind;
use jf_db::ContentRestrictions;
use jf_db::ItemQuery;
use jf_db::ItemSortField;
use jf_db::SeasonEpisode;
use jf_db::SortDirection;
use jf_db::SortSpec;
use jf_db::TotalCount;
use jf_db::UserDetails;

use crate::ApiError;
use crate::AppState;
use crate::episode_order;

/// What the next-up list depends on.
#[derive(Debug, Clone, Copy)]
pub struct NextUpSettings {
    /// Next episodes the user has started count (`enableResumable`).
    pub include_resumable: bool,
    /// Also offer played series again, most recently watched first
    /// (`enableRewatching`).
    pub include_rewatching: bool,
    /// `DisplaySpecialsWithinSeasons`.
    pub specials_in_seasons: bool,
}

/// One series' candidate, with when it was last watched.
struct Candidate {
    last_watched: Option<DateTime<Utc>>,
    episode: Option<Item>,
}

/// The next episode of each of `series` (in the given order); with
/// rewatching, the played variants too, everything ordered by when the
/// series was last watched.
///
/// # Errors
/// A query fails.
pub async fn next_up_episodes(
    state: &AppState,
    user: &UserDetails,
    series: &[ItemId],
    settings: NextUpSettings,
) -> Result<Vec<Item>, ApiError> {
    let mut candidates = Vec::with_capacity(series.len());
    for id in series {
        candidates.push(next_up(state, user, *id, settings, Watched::Unplayed).await?);
    }
    if settings.include_rewatching {
        for id in series {
            candidates.push(next_up(state, user, *id, settings, Watched::Played).await?);
        }
        // `OrderByDescending` is stable; no date sorts last.
        candidates.sort_by_key(|candidate| std::cmp::Reverse(candidate.last_watched));
    }
    Ok(candidates
        .into_iter()
        .filter_map(|candidate| candidate.episode)
        .collect())
}

/// Whether the next episode is among the unplayed or (rewatching) the
/// played ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Watched {
    Unplayed,
    Played,
}

/// `GetNextUp(seriesKey, ...)`: after the last watched episode (highest
/// season and number among the played, or most recently played when
/// rewatching), the next one by season and number; specials that air in
/// between come first.
async fn next_up(
    state: &AppState,
    user: &UserDetails,
    series: ItemId,
    settings: NextUpSettings,
    watched: Watched,
) -> Result<Candidate, ApiError> {
    let repository = state.database.items();
    let numbers = [ItemSortField::ParentIndexNumber, ItemSortField::IndexNumber];
    let mut last_sort = Vec::new();
    if watched == Watched::Played {
        last_sort.push(descending(ItemSortField::DatePlayed));
    }
    last_sort.extend(numbers.map(descending));
    let last_query = ItemQuery {
        is_played: Some(true),
        limit: Some(1),
        sort: last_sort,
        ..episodes_of(user, series)
    };
    let last = repository.query(&last_query).await?.items.pop();
    let mut next_query = ItemQuery {
        is_played: Some(watched == Watched::Played),
        is_virtual: Some(false),
        limit: Some(1),
        sort: numbers.map(ascending).to_vec(),
        ..episodes_of(user, series)
    };
    if let Some(last) = &last
        && let Some(season) = last.parent_index_number
        && let Some(episode) = last
            .episode
            .as_ref()
            .and_then(|data| data.index_number_end)
            .or(last.index_number)
    {
        next_query.min_season_episode = Some(SeasonEpisode {
            season,
            episode: episode + 1,
        });
    }
    let mut next = repository.query(&next_query).await?.items.pop();
    if settings.specials_in_seasons {
        next = with_specials(state, user, series, watched, last.as_ref(), next).await?;
    }
    if let Some(episode) = &next
        && !settings.include_resumable
        && started(state, user, episode).await?
    {
        next = None;
    }
    let last_watched = match &last {
        Some(last) => Some(last_played(state, user, last).await?),
        None => None,
    };
    Ok(Candidate {
        last_watched,
        episode: next,
    })
}

/// Among the specials that air within seasons, the last watched episode
/// and the next one: the first after the last watched in aired order.
async fn with_specials(
    state: &AppState,
    user: &UserDetails,
    series: ItemId,
    watched: Watched,
    last: Option<&Item>,
    next: Option<Item>,
) -> Result<Option<Item>, ApiError> {
    let query = ItemQuery {
        parent_index_number: Some(0),
        parent_index_number_not: None,
        is_played: Some(watched == Watched::Played),
        is_virtual: Some(false),
        ..episodes_of(user, series)
    };
    let mut considered: Vec<Item> = state.database.items().query(&query).await?.items;
    considered.retain(|special| {
        special.episode.as_ref().is_some_and(|data| {
            data.airs_before_season.is_some() || data.airs_after_season.is_some()
        })
    });
    considered.extend(last.cloned());
    considered.extend(next);
    let mut ordered: Vec<&Item> = considered.iter().collect();
    episode_order::sort_aired(&mut ordered);
    let start = match last {
        Some(last) => ordered
            .iter()
            .position(|episode| episode.id == last.id)
            .map_or(ordered.len(), |index| index + 1),
        None => 0,
    };
    Ok(ordered.get(start).map(|episode| (*episode).clone()))
}

/// Whether the user has a resume position in `episode`.
async fn started(state: &AppState, user: &UserDetails, episode: &Item) -> Result<bool, ApiError> {
    let data = state
        .database
        .user_data()
        .get(user.id, &episode.user_data_key)
        .await?;
    Ok(data.is_some_and(|data| data.playback_position_ticks > 0))
}

/// When the user last played `episode`; a day after the minimum when it
/// was played without a date (Jellyfin's `MinValue.AddDays(1)`).
async fn last_played(
    state: &AppState,
    user: &UserDetails,
    episode: &Item,
) -> Result<DateTime<Utc>, ApiError> {
    let data = state
        .database
        .user_data()
        .get(user.id, &episode.user_data_key)
        .await?;
    Ok(data
        .and_then(|data| data.last_played_date)
        .unwrap_or(DateTime::<Utc>::MIN_UTC + chrono::Duration::days(1)))
}

/// The series' episodes the user may see, outside the specials season.
fn episodes_of(user: &UserDetails, series: ItemId) -> ItemQuery {
    ItemQuery {
        user_id: Some(user.id),
        restrictions: Some(ContentRestrictions::for_user(user)),
        include_kinds: vec![ItemKind::Episode],
        series_id: Some(series),
        parent_index_number_not: Some(0),
        total_count: TotalCount::Skip,
        ..ItemQuery::default()
    }
}

const fn ascending(field: ItemSortField) -> SortSpec {
    SortSpec {
        field,
        direction: SortDirection::Ascending,
    }
}

const fn descending(field: ItemSortField) -> SortSpec {
    SortSpec {
        field,
        direction: SortDirection::Descending,
    }
}
