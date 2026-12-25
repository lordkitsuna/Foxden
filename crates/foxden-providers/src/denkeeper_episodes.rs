//! `DenkeeperEpisodes`: the seasons Denkeeper was asked about lately,
//! and which of its series each library series is (ADR 0081). Answers
//! are kept briefly: a page asks again when it is opened again, and a
//! search or download changes them.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;
use std::time::Duration;
use std::time::Instant;

use foxden_core::ProviderIds;

use crate::DenkeeperClient;
use crate::DenkeeperEpisode;
use crate::DenkeeperError;

/// How long a season's episodes are kept.
const SEASON_TIME: Duration = Duration::from_secs(60);

/// How long a found series is kept.
const SERIES_TIME: Duration = Duration::from_secs(600);

/// How long "Denkeeper has no such series" is kept: it may be added.
const UNKNOWN_SERIES_TIME: Duration = Duration::from_secs(60);

/// The most entries of each kind; past it, the expired go, then all.
const MAX_ENTRIES: usize = 1000;

/// A library series to find in Denkeeper.
#[derive(Debug, Clone, Copy)]
pub struct SeriesLookup<'a> {
    /// The library's id for the series, the cache key.
    pub key: &'a str,
    /// The provider ids of one of its episodes (its `sonarr` id names
    /// Denkeeper's episode).
    pub episode: &'a ProviderIds,
    /// The series' own provider ids.
    pub series: &'a ProviderIds,
}

/// A season of a Denkeeper series.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct SeasonKey {
    series_id: i64,
    season: i32,
}

/// A season's episodes, shared with the requests reading them.
type SeasonEpisodes = Arc<Vec<DenkeeperEpisode>>;

/// A value and when it stops being used.
#[derive(Debug)]
struct Kept<T> {
    until: Instant,
    value: T,
}

/// What Denkeeper said lately.
#[derive(Debug, Default)]
pub struct DenkeeperEpisodes {
    /// Library series key → Denkeeper series id, `None` for unknown.
    series: Mutex<HashMap<String, Kept<Option<i64>>>>,
    seasons: Mutex<HashMap<SeasonKey, Kept<SeasonEpisodes>>>,
}

impl DenkeeperEpisodes {
    /// Forgets everything (the connection changed).
    pub fn forget(&self) {
        self.series
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.seasons
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }

    /// The episodes Denkeeper lists for `season` of the series
    /// `lookup` names; `None` when Denkeeper does not have the series.
    ///
    /// # Errors
    /// Denkeeper failed; nothing is kept then.
    pub async fn season(
        &self,
        client: &DenkeeperClient,
        lookup: SeriesLookup<'_>,
        season: i32,
    ) -> Result<Option<SeasonEpisodes>, DenkeeperError> {
        let Some(series_id) = self.series_id(client, lookup).await? else {
            return Ok(None);
        };
        let key = SeasonKey { series_id, season };
        let now = Instant::now();
        if let Some(kept) = fresh(&self.seasons, &key, now) {
            return Ok(Some(kept));
        }
        let episodes = Arc::new(client.season_episodes(series_id, season).await?);
        keep(&self.seasons, key, Arc::clone(&episodes), now + SEASON_TIME);
        Ok(Some(episodes))
    }

    async fn series_id(
        &self,
        client: &DenkeeperClient,
        lookup: SeriesLookup<'_>,
    ) -> Result<Option<i64>, DenkeeperError> {
        let now = Instant::now();
        if let Some(kept) = fresh(&self.series, lookup.key, now) {
            return Ok(kept);
        }
        let found = client.find_series(lookup.episode, lookup.series).await?;
        let time = if found.is_some() {
            SERIES_TIME
        } else {
            UNKNOWN_SERIES_TIME
        };
        keep(&self.series, lookup.key.to_owned(), found, now + time);
        Ok(found)
    }
}

/// The value kept under `key`, if it has not expired.
fn fresh<K, Q, T>(map: &Mutex<HashMap<K, Kept<T>>>, key: &Q, now: Instant) -> Option<T>
where
    K: std::borrow::Borrow<Q> + std::hash::Hash + Eq,
    Q: std::hash::Hash + Eq + ?Sized,
    T: Clone,
{
    let map = map.lock().unwrap_or_else(PoisonError::into_inner);
    map.get(key)
        .filter(|kept| kept.until > now)
        .map(|kept| kept.value.clone())
}

/// Keeps `value` under `key` until `until`, making room first.
fn keep<K, T>(map: &Mutex<HashMap<K, Kept<T>>>, key: K, value: T, until: Instant)
where
    K: std::hash::Hash + Eq,
{
    let mut map = map.lock().unwrap_or_else(PoisonError::into_inner);
    if map.len() >= MAX_ENTRIES {
        let now = Instant::now();
        map.retain(|_, kept| kept.until > now);
        if map.len() >= MAX_ENTRIES {
            map.clear();
        }
    }
    map.insert(key, Kept { until, value });
}
