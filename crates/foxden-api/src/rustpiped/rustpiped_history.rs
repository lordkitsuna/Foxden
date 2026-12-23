//! Watch state shared with rustpiped (ADR 0010, P20.9g): a user's
//! progress in their Subscriptions videos goes to their rustpiped
//! history (`POST /x/history`), and the history's positions come back,
//! so a video started in one place resumes in the other (another
//! device, rustpiped's own players). The latest position wins.
//!
//! - Pushed: playback reports (every `PUSH_EVERY` at most while playing,
//!   always when stopped), and marking played (the end) or unplayed
//!   (forgotten).
//! - Pulled: the history down to the newest entry read before, at each
//!   sync; and its first page when the owner opens an episode.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;
use std::time::Instant;

use chrono::DateTime;
use chrono::Utc;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::PathCase;
use foxden_core::UserItemData;
use foxden_core::ticks;
use foxden_providers::HistoryEntry;
use foxden_providers::RemoteService;
use foxden_providers::RustpipedClient;
use foxden_providers::RustpipedKey;
use foxden_providers::VideoId;
use uuid::Uuid;

use crate::AppState;
use crate::events::server_event::UserDataReason;
use crate::events::server_events;
use crate::rustpiped::remote_playback;
use crate::rustpiped::remote_playback::RemotePlaybackError;
use crate::rustpiped::rustpiped_routes;

/// The shortest time between two progress pushes of one video.
const PUSH_EVERY: Duration = Duration::from_secs(30);
/// History entries read when an episode is opened.
const OPEN_ENTRIES: u32 = 50;
/// History entries read per page.
const PAGE: u32 = 200;
/// The most pages one sync reads.
const MAX_PAGES: usize = 5;
/// Positions closer than this are the same (a pushed one coming back).
const SAME_POSITION_TICKS: i64 = 5 * ticks::PER_SECOND;

/// When each user's videos were last pushed.
#[derive(Debug, Default)]
pub struct HistoryPushes {
    last: Mutex<HashMap<(Uuid, String), Instant>>,
}

impl HistoryPushes {
    /// Whether a progress push of `video` is due (and notes it).
    fn due(&self, user_id: Uuid, video: &VideoId) -> bool {
        let mut last = self.last.lock().expect("the push times are not poisoned");
        last.retain(|_, pushed| pushed.elapsed() < PUSH_EVERY);
        let key = (user_id, video.as_str().to_owned());
        if last.contains_key(&key) {
            return false;
        }
        last.insert(key, Instant::now());
        true
    }
}

/// After playback saved `data` of `item` for `user_id`: pushes the
/// position to rustpiped in the background (`stopped` always, progress
/// every `PUSH_EVERY` at most). Nothing for other items or users.
pub fn after_playback(
    state: &AppState,
    user_id: Uuid,
    item: &Item,
    data: &UserItemData,
    stopped: bool,
) {
    let Some(video) = owned_video(item, user_id) else {
        return;
    };
    if !stopped && !state.rustpiped.history_pushes.due(user_id, &video) {
        return;
    }
    let duration = run_time(item);
    let position = if data.played && data.playback_position_ticks == 0 {
        duration.unwrap_or_default()
    } else {
        ticks_to_duration(data.playback_position_ticks)
    };
    push(state, user_id, video, Some((position, duration)));
}

/// After `items` were marked played (or unplayed) by `user_id`: their
/// end recorded (or the videos forgotten) in rustpiped's history.
pub fn after_marked(state: &AppState, user_id: Uuid, items: &[Item], played: bool) {
    for item in items {
        let Some(video) = owned_video(item, user_id) else {
            continue;
        };
        let position = played.then(|| {
            let duration = run_time(item);
            (duration.unwrap_or_default(), duration)
        });
        push(state, user_id, video, position);
    }
}

/// Records `position` (and the duration) of `video`, or forgets it, in
/// the background; failures are logged.
fn push(
    state: &AppState,
    user_id: Uuid,
    video: VideoId,
    position: Option<(Duration, Option<Duration>)>,
) {
    let state = state.clone();
    tokio::spawn(async move {
        let result = async {
            let Some(client) = client_for(&state, user_id).await? else {
                return Ok(());
            };
            match position {
                Some((position, duration)) => {
                    client.record_history(&video, position, duration).await?
                }
                None => client.forget_history(&video).await?,
            }
            Ok::<_, RemotePlaybackError>(())
        }
        .await;
        if let Err(error) = result {
            tracing::warn!(user = %user_id, %error, "the rustpiped history cannot be updated");
        }
    });
}

/// The user's rustpiped client, when an address is set and they are
/// linked.
async fn client_for(
    state: &AppState,
    user_id: Uuid,
) -> Result<Option<RustpipedClient>, RemotePlaybackError> {
    let address = rustpiped_routes::load_settings(state)?.address;
    if address.is_empty() {
        return Ok(None);
    }
    let Some(account) = state.database.rustpiped_accounts().get(user_id).await? else {
        return Ok(None);
    };
    let key = RustpipedKey::new(account.api_key);
    Ok(Some(RustpipedClient::try_new(
        &state.rustpiped.http,
        &address,
        &key,
    )?))
}

/// Brings the positions of `owner`'s history into their episodes: the
/// entries newer than `down_to` (at most `MAX_PAGES` pages), or only the
/// first page of `first_page_only` entries. The newest entry's time.
///
/// # Errors
/// rustpiped or the database fails.
pub async fn pull(
    state: &AppState,
    client: &RustpipedClient,
    owner: Uuid,
    down_to: Option<DateTime<Utc>>,
    first_page_only: Option<u32>,
) -> Result<Option<DateTime<Utc>>, RemotePlaybackError> {
    let mut entries: Vec<HistoryEntry> = Vec::new();
    let mut before = None;
    for _ in 0..MAX_PAGES {
        let page = client
            .history_page(before, first_page_only.unwrap_or(PAGE))
            .await?;
        let reached_known = page
            .items
            .iter()
            .any(|entry| down_to.is_some_and(|down_to| entry.watched_at <= down_to));
        entries.extend(
            page.items
                .into_iter()
                .filter(|entry| down_to.is_none_or(|down_to| entry.watched_at > down_to)),
        );
        before = page.next_before;
        if reached_known || before.is_none() || first_page_only.is_some() {
            break;
        }
    }
    let newest = entries.iter().map(|entry| entry.watched_at).max();
    apply(state, owner, &entries).await?;
    Ok(newest)
}

/// Applies `entries` to `owner`'s episodes of those videos.
async fn apply(
    state: &AppState,
    owner: Uuid,
    entries: &[HistoryEntry],
) -> Result<(), RemotePlaybackError> {
    let youtube: Vec<&HistoryEntry> = entries
        .iter()
        .filter(|entry| {
            entry
                .service
                .is_none_or(|service| service == RemoteService::Youtube)
        })
        .collect();
    if youtube.is_empty() {
        return Ok(());
    }
    // The newest entry of each video.
    let mut by_id: HashMap<ItemId, &HistoryEntry> = HashMap::new();
    for entry in youtube {
        let id = video_item_id(state, owner, &entry.id);
        if by_id
            .get(&id)
            .is_none_or(|known| known.watched_at < entry.watched_at)
        {
            by_id.insert(id, entry);
        }
    }
    let ids: Vec<ItemId> = by_id.keys().copied().collect();
    let items = state.database.items().get_many(&ids).await?;
    let keys: Vec<String> = items
        .iter()
        .map(|item| item.user_data_key.clone())
        .collect();
    let turn = state.user_data_changes.turn(owner).await;
    let mut stored: HashMap<String, UserItemData> = state
        .database
        .user_data()
        .get_many(owner, &keys)
        .await?
        .into_iter()
        .map(|data| (data.key.clone(), data))
        .collect();
    let max_resume_pct = state.config.server().max_resume_pct;
    let mut changed = Vec::new();
    for item in items {
        let Some(entry) = by_id.get(&item.id) else {
            continue;
        };
        let mut data = stored
            .remove(&item.user_data_key)
            .unwrap_or_else(|| UserItemData::new(item.user_data_key.clone()));
        if merge(&mut data, entry, item.run_time_ticks, max_resume_pct) {
            state.database.user_data().save(owner, &data).await?;
            changed.push(item);
        }
    }
    drop(turn);
    if !changed.is_empty() {
        server_events::user_data_saved(state, owner, &changed, UserDataReason::UpdateUserData);
    }
    Ok(())
}

/// Takes `entry`'s position into `data` when it is newer than the last
/// play here and says something new; whether `data` changed. Past
/// `max_resume_pct` of the run time the video counts as played.
fn merge(
    data: &mut UserItemData,
    entry: &HistoryEntry,
    run_time_ticks: Option<i64>,
    max_resume_pct: i32,
) -> bool {
    if data
        .last_played_date
        .is_some_and(|last| last >= entry.watched_at)
    {
        return false;
    }
    let ticks = entry
        .position
        .and_then(|position| i64::try_from(position.as_millis()).ok())
        .map_or(0, |milliseconds| milliseconds * 10_000);
    let finished = run_time_ticks
        .filter(|run_time| *run_time > 0)
        .is_some_and(|run_time| ticks * 100 >= run_time * i64::from(max_resume_pct));
    let (played, position) = if finished {
        (true, 0)
    } else {
        (data.played, ticks)
    };
    if played == data.played
        && (position - data.playback_position_ticks).abs() < SAME_POSITION_TICKS
    {
        return false;
    }
    if finished && !data.played {
        data.play_count += 1;
    }
    data.played = played;
    data.playback_position_ticks = position;
    data.last_played_date = Some(entry.watched_at);
    true
}

/// The latest positions (the history's first page, `OPEN_ENTRIES`
/// entries) into `viewer`'s episodes, when `item` is theirs: for an
/// episode being opened, so it resumes where another device stopped.
///
/// # Errors
/// rustpiped or the database fails.
pub async fn pull_on_open(
    state: &AppState,
    viewer: Uuid,
    item: &Item,
) -> Result<(), RemotePlaybackError> {
    if owned_video(item, viewer).is_none() {
        return Ok(());
    }
    let Some(client) = client_for(state, viewer).await? else {
        return Ok(());
    };
    pull(state, &client, viewer, None, Some(OPEN_ENTRIES)).await?;
    Ok(())
}

/// The YouTube video of `item` when it is in `user_id`'s own library.
fn owned_video(item: &Item, user_id: Uuid) -> Option<VideoId> {
    (remote_playback::owner_of(item) == Some(user_id))
        .then(|| remote_playback::video_of(item))
        .flatten()
}

/// The id of `owner`'s episode of `video` (as the sync makes it).
fn video_item_id(state: &AppState, owner: Uuid, video: &str) -> ItemId {
    let path = format!("rustpiped://{owner}/youtube/video/{video}");
    let data_dir = state.environment.paths.data_dir.to_string_lossy();
    ItemId::from_key(ItemKind::Episode, &path, &data_dir, PathCase::Sensitive)
        .expect("an episode has a .NET type and a path")
}

fn run_time(item: &Item) -> Option<Duration> {
    item.run_time_ticks
        .filter(|ticks| *ticks > 0)
        .map(ticks_to_duration)
}

fn ticks_to_duration(ticks: i64) -> Duration {
    Duration::from_nanos(u64::try_from(ticks).unwrap_or(0).saturating_mul(100))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use chrono::DateTime;
    use chrono::TimeDelta;
    use chrono::Utc;
    use foxden_core::UserItemData;
    use foxden_providers::HistoryEntry;

    use super::merge;

    const HOUR_TICKS: i64 = 3600 * 10_000_000;

    fn entry(position_seconds: u64, watched_at: DateTime<Utc>) -> HistoryEntry {
        HistoryEntry {
            service: None,
            id: "abc".to_owned(),
            position: Some(Duration::from_secs(position_seconds)),
            duration: None,
            watched_at,
        }
    }

    #[test]
    fn newer_positions_win() {
        let now = Utc::now();
        let mut data = UserItemData::new("k".to_owned());
        data.last_played_date = Some(now - TimeDelta::hours(1));
        assert!(
            merge(&mut data, &entry(600, now), Some(HOUR_TICKS), 90),
            "newer"
        );
        assert_eq!(
            data.playback_position_ticks,
            600 * 10_000_000,
            "10 minutes in"
        );
        assert!(
            !merge(
                &mut data,
                &entry(1200, now - TimeDelta::hours(2)),
                Some(HOUR_TICKS),
                90
            ),
            "older: ignored"
        );
        assert!(
            !merge(
                &mut data,
                &entry(602, now + TimeDelta::seconds(1)),
                Some(HOUR_TICKS),
                90
            ),
            "the same position: nothing new"
        );
    }

    #[test]
    fn near_the_end_is_played() {
        let now = Utc::now();
        let mut data = UserItemData::new("k".to_owned());
        assert!(
            merge(&mut data, &entry(3400, now), Some(HOUR_TICKS), 90),
            "95 %"
        );
        assert!(data.played, "played");
        assert_eq!(data.playback_position_ticks, 0, "no resume point");
        assert_eq!(data.play_count, 1, "counted once");
    }
}
