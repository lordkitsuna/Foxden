//! `TVSeriesManager.GetNextUp`: for each series a user is watching, the
//! episode to play next.

use std::cmp::Ordering;
use std::collections::HashMap;

use chrono::DateTime;
use chrono::Utc;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::UserItemData;
use foxden_db::ContentRestrictions;
use foxden_db::Database;
use foxden_db::ItemLists;
use foxden_db::ItemQuery;
use foxden_db::TotalCount;
use foxden_db::UserDetails;

use crate::LibraryError;
use crate::series::episode_order;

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
struct Candidate<'a> {
    last_watched: Option<DateTime<Utc>>,
    episode: Option<&'a Item>,
}

/// The next episode of each of `series` (in the given order); with
/// rewatching, the played variants too, everything ordered by when the
/// series was last watched. With `wanted`, only until that many are
/// found (not with rewatching, which orders them all): the series are
/// taken in batches, `wanted` first and twice as many each time after,
/// as a user may have watched hundreds of series of hundreds of episodes
/// and a page shows a few dozen (most watched series have a next
/// episode). A few queries per batch: the series' episodes as outlines
/// and the user's data for them; then the chosen episodes, with `lists`.
///
/// # Errors
/// A query fails.
pub async fn next_up_episodes(
    database: &Database,
    user: &UserDetails,
    series: &[ItemId],
    settings: NextUpSettings,
    wanted: Option<usize>,
    lists: ItemLists,
) -> Result<Vec<Item>, LibraryError> {
    let wanted = wanted.filter(|_| !settings.include_rewatching);
    let mut batch = wanted.unwrap_or(series.len()).max(1);
    let mut chosen = Vec::new();
    let mut rest = series;
    while !rest.is_empty() {
        let (taken, left) = rest.split_at(batch.min(rest.len()));
        chosen.extend(next_up_ids(database, user, taken, settings).await?);
        if wanted.is_some_and(|wanted| chosen.len() >= wanted) {
            break;
        }
        rest = left;
        batch = batch.saturating_mul(2);
    }
    Ok(database.items().get_many_with(&chosen, lists).await?)
}

/// The ids of [`next_up_episodes`] among `series`, as the per-series
/// queries of `GetNextUp` would choose them.
async fn next_up_ids(
    database: &Database,
    user: &UserDetails,
    series: &[ItemId],
    settings: NextUpSettings,
) -> Result<Vec<ItemId>, LibraryError> {
    if series.is_empty() {
        return Ok(Vec::new());
    }
    let query = ItemQuery {
        user_id: Some(user.id),
        restrictions: Some(ContentRestrictions::for_user(user)),
        include_kinds: vec![ItemKind::Episode],
        // By `series_id` (`items_series_order`): through the ancestor
        // table, every episode was a probe of its own.
        series_ids: series.to_vec(),
        total_count: TotalCount::Skip,
        ..ItemQuery::default()
    };
    // Outlines: the series' episodes run to tens of thousands, and only
    // one of each series is shown.
    let episodes = database.items().outlines(&query).await?;
    let keys: Vec<String> = episodes
        .iter()
        .map(|episode| episode.user_data_key.clone())
        .collect();
    let mut data = HashMap::new();
    for stored in database.user_data().get_many(user.id, &keys).await? {
        data.insert(stored.key.clone(), stored);
    }
    let mut by_series: HashMap<ItemId, Vec<&Item>> = HashMap::new();
    for episode in &episodes {
        if let Some(id) = episode.links.series_id {
            by_series.entry(id).or_default().push(episode);
        }
    }
    let watched = UserData { data: &data };
    let mut candidates = Vec::with_capacity(series.len());
    let mut variants = vec![Watched::Unplayed];
    if settings.include_rewatching {
        variants.push(Watched::Played);
    }
    for variant in variants {
        for id in series {
            let episodes = by_series.get(id).map_or(&[][..], Vec::as_slice);
            candidates.push(next_up(episodes, watched, settings, variant));
        }
    }
    if settings.include_rewatching {
        // `OrderByDescending` is stable; no date sorts last.
        candidates.sort_by_key(|candidate| std::cmp::Reverse(candidate.last_watched));
    }
    Ok(candidates
        .iter()
        .filter_map(|candidate| candidate.episode.map(|episode| episode.id))
        .collect())
}

/// Whether the next episode is among the unplayed or (rewatching) the
/// played ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Watched {
    Unplayed,
    Played,
}

/// The user's data for the episodes, by user data key.
#[derive(Clone, Copy)]
struct UserData<'a> {
    data: &'a HashMap<String, UserItemData>,
}

impl<'a> UserData<'a> {
    fn of(self, episode: &Item) -> Option<&'a UserItemData> {
        self.data.get(&episode.user_data_key)
    }

    fn played(self, episode: &Item) -> bool {
        self.of(episode).is_some_and(|data| data.played)
    }

    fn date_played(self, episode: &Item) -> Option<DateTime<Utc>> {
        self.of(episode).and_then(|data| data.last_played_date)
    }
}

/// `GetNextUp(seriesKey, ...)` over one series' `episodes`: after the
/// last watched episode (highest season and number among the played, or
/// most recently played when rewatching), the next one by season and
/// number; specials that air in between come first. Orders follow the
/// SQL the queries used: nulls first ascending and last descending, then
/// the id.
fn next_up<'a>(
    episodes: &[&'a Item],
    data: UserData<'_>,
    settings: NextUpSettings,
    watched: Watched,
) -> Candidate<'a> {
    let wanted_played = watched == Watched::Played;
    let regular = || {
        episodes
            .iter()
            .copied()
            .filter(|episode| episode.parent_index_number != Some(0))
    };
    let last = regular()
        .filter(|episode| data.played(episode))
        .min_by(|left, right| {
            let by_date = if watched == Watched::Played {
                data.date_played(right).cmp(&data.date_played(left))
            } else {
                Ordering::Equal
            };
            by_date
                .then_with(|| right.parent_index_number.cmp(&left.parent_index_number))
                .then_with(|| right.index_number.cmp(&left.index_number))
                .then_with(|| left.id.as_uuid().cmp(&right.id.as_uuid()))
        });
    let after = last.and_then(|last| {
        let season = last.parent_index_number?;
        let episode = last
            .episode
            .as_ref()
            .and_then(|data| data.index_number_end)
            .or(last.index_number)?;
        Some((season, episode + 1))
    });
    let mut next = regular()
        .filter(|episode| data.played(episode) == wanted_played && !episode.is_virtual)
        .filter(|episode| {
            after.is_none_or(|(season, number)| is_at_or_after(episode, season, number))
        })
        .min_by(|left, right| {
            left.parent_index_number
                .cmp(&right.parent_index_number)
                .then_with(|| left.index_number.cmp(&right.index_number))
                .then_with(|| left.id.as_uuid().cmp(&right.id.as_uuid()))
        });
    if settings.specials_in_seasons {
        next = with_specials(episodes, data, wanted_played, last, next);
    }
    if let Some(episode) = next
        && !settings.include_resumable
        && data
            .of(episode)
            .is_some_and(|data| data.playback_position_ticks > 0)
    {
        next = None;
    }
    // A day after the minimum when played without a date (Jellyfin's
    // `MinValue.AddDays(1)`).
    let last_watched = last.map(|last| {
        data.date_played(last)
            .unwrap_or(DateTime::<Utc>::MIN_UTC + chrono::Duration::days(1))
    });
    Candidate {
        last_watched,
        episode: next,
    }
}

/// `MinSeasonEpisode`: in a later season, or this one from `number` on
/// (unnumbered episodes never are).
fn is_at_or_after(episode: &Item, season: i32, number: i32) -> bool {
    match episode.parent_index_number {
        Some(found) if found > season => true,
        Some(found) if found == season => episode.index_number.is_some_and(|index| index >= number),
        _ => false,
    }
}

/// Among the specials that air within seasons, the last watched episode
/// and the next one: the first after the last watched in aired order.
fn with_specials<'a>(
    episodes: &[&'a Item],
    data: UserData<'_>,
    wanted_played: bool,
    last: Option<&'a Item>,
    next: Option<&'a Item>,
) -> Option<&'a Item> {
    let mut considered: Vec<&Item> = episodes
        .iter()
        .copied()
        .filter(|episode| {
            episode.parent_index_number == Some(0)
                && data.played(episode) == wanted_played
                && !episode.is_virtual
                && episode.episode.as_ref().is_some_and(|data| {
                    data.airs_before_season.is_some() || data.airs_after_season.is_some()
                })
        })
        .collect();
    // The query's default order: sort name, name, id.
    considered.sort_by(|left, right| {
        left.names
            .sort_name
            .cmp(&right.names.sort_name)
            .then_with(|| left.names.name.cmp(&right.names.name))
            .then_with(|| left.id.as_uuid().cmp(&right.id.as_uuid()))
    });
    considered.extend(last);
    considered.extend(next);
    episode_order::sort_aired(&mut considered);
    let start = match last {
        Some(last) => considered
            .iter()
            .position(|episode| episode.id == last.id)
            .map_or(considered.len(), |index| index + 1),
        None => 0,
    };
    considered.get(start).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SETTINGS: NextUpSettings = NextUpSettings {
        include_resumable: false,
        include_rewatching: false,
        specials_in_seasons: false,
    };

    fn episode(season: i32, number: i32) -> Item {
        let id = ItemId::from_uuid(uuid::Uuid::from_u128(
            u128::try_from(season * 100 + number).expect("positive"),
        ));
        let mut episode = Item::new(id, ItemKind::Episode, &format!("S{season}E{number}"));
        episode.parent_index_number = Some(season);
        episode.index_number = Some(number);
        episode
    }

    /// The next episode's name given the played ones (and positions).
    fn next_name(episodes: &[Item], played: &[&str], started: &[&str]) -> Option<String> {
        let mut data = HashMap::new();
        for episode in episodes {
            let mut stored = UserItemData::new(episode.user_data_key.clone());
            stored.played = played.contains(&episode.names.name.as_str());
            if started.contains(&episode.names.name.as_str()) {
                stored.playback_position_ticks = 1;
            }
            data.insert(stored.key.clone(), stored);
        }
        let refs: Vec<&Item> = episodes.iter().collect();
        let candidate = next_up(&refs, UserData { data: &data }, SETTINGS, Watched::Unplayed);
        candidate.episode.map(|episode| episode.names.name.clone())
    }

    #[test]
    fn after_the_highest_played_episode() {
        let episodes = [episode(1, 1), episode(1, 2), episode(2, 1), episode(2, 2)];
        assert_eq!(
            next_name(&episodes, &["S1E1", "S2E1"], &[]).as_deref(),
            Some("S2E2"),
            "the last watched is the highest, not the first"
        );
        assert_eq!(next_name(&episodes, &[], &[]).as_deref(), Some("S1E1"));
    }

    #[test]
    fn missing_and_started_episodes() {
        let mut missing = episode(1, 2);
        missing.is_virtual = true;
        let episodes = [episode(1, 1), missing, episode(1, 3)];
        assert_eq!(
            next_name(&episodes, &["S1E1"], &[]).as_deref(),
            Some("S1E3"),
            "missing episodes are skipped"
        );
        assert_eq!(
            next_name(&episodes, &["S1E1"], &["S1E3"]),
            None,
            "a started next episode is left to resume"
        );
    }
}
