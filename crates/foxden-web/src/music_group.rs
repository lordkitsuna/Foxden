//! `MusicGroup`: the music player in a SyncPlay group (P21.6, ADR 0065).
//! While the group plays tracks, the bar shows the group's queue (its
//! tracks, looked up once each) instead of the browser's own, which stays
//! kept for after; its steps and reports are the video player's
//! (`GroupFollow`), on the playing `<audio>` element.

use std::collections::HashMap;

use leptos::prelude::*;

use crate::group_follow::GroupFollow;
use crate::group_message::QueueUpdate;
use crate::music_player::MusicTarget;
use crate::music_queue::MusicQueue;
use crate::music_queue::QueueEntry;
use crate::track_item::TrackItems;

/// The most ids one lookup asks for (the address stays short).
const LOOKUP_CHUNK: usize = 100;

/// The group's side of the music player; all `Copy`.
#[derive(Debug, Clone, Copy)]
pub struct MusicGroup {
    /// Timed steps and reports, as the video player's.
    pub follow: GroupFollow,
    /// The bar shows and plays the group's queue.
    pub active: RwSignal<bool>,
    /// The group's last queue update.
    update: StoredValue<Option<QueueUpdate>>,
    /// Items looked up: a track's entry, `None` for another item.
    known: StoredValue<HashMap<String, Option<QueueEntry>>>,
    /// The queue entry (`PlaylistItemId`) of each track the bar shows.
    rows: StoredValue<Vec<String>>,
}

impl Default for MusicGroup {
    fn default() -> Self {
        Self::new()
    }
}

impl MusicGroup {
    pub fn new() -> Self {
        Self {
            follow: GroupFollow::new(),
            active: RwSignal::new(false),
            update: StoredValue::new(None),
            known: StoredValue::new(HashMap::new()),
            rows: StoredValue::new(Vec::new()),
        }
    }

    /// The bar follows the group.
    pub fn is_active(self) -> bool {
        self.active.get_untracked()
    }

    /// Keeps the group's latest queue.
    pub fn set_update(self, update: &QueueUpdate) {
        self.update.set_value(Some(update.clone()));
    }

    /// Looks up the last update's items not known yet, and `item_id`.
    pub async fn look_up(self, target: &MusicTarget, item_id: Option<&str>) {
        let mut ids: Vec<String> = self.update.with_value(|update| {
            let entries = update.as_ref().map(|update| update.entries.as_slice());
            entries
                .unwrap_or_default()
                .iter()
                .map(|entry| entry.item_id.clone())
                .collect()
        });
        ids.extend(item_id.map(str::to_owned));
        ids.sort_unstable();
        ids.dedup();
        ids.retain(|id| self.known.with_value(|known| !known.contains_key(id)));
        for chunk in ids.chunks(LOOKUP_CHUNK) {
            let mut path = format!("Items?Ids={}", chunk.join(","));
            // A guest has no user of its own (P21.5).
            if !target.user_id.is_empty() {
                path.push_str(&format!("&UserId={}", target.user_id));
            }
            let Ok(answer) = target.api.get_json::<TrackItems>(&path).await else {
                return;
            };
            self.known.update_value(|known| {
                // Asked and not answered (gone, or not the user's): no track.
                for id in chunk {
                    known.entry(id.clone()).or_insert(None);
                }
                for item in answer.items {
                    let id = item.id.clone();
                    let entry = item.is_track().then(|| item.into_entry());
                    known.insert(id, entry);
                }
            });
        }
    }

    /// Whether `item_id` is a track, once looked up.
    pub fn is_track(self, item_id: &str) -> Option<bool> {
        self.known
            .with_value(|known| known.get(item_id).map(Option::is_some))
    }

    /// The bar's queue for the last update, keeping `history`.
    pub fn queue(self, history: Vec<QueueEntry>) -> Option<MusicQueue> {
        let update = self.update.get_value()?;
        let (queue, rows) = self
            .known
            .with_value(|known| mirror(&update, known, history));
        self.rows.set_value(rows);
        Some(queue)
    }

    /// The bar's row of queue entry `entry`.
    pub fn row_of(self, entry: &str) -> Option<usize> {
        self.rows
            .with_value(|rows| rows.iter().position(|row| row == entry))
    }

    /// The group has no queue yet: what the bar plays goes to it.
    pub fn has_no_queue(self) -> bool {
        self.update.with_value(|update| {
            update
                .as_ref()
                .is_none_or(|update| update.entries.is_empty())
        })
    }

    /// The queue entry of the bar's row `index`.
    pub fn row(self, index: usize) -> Option<String> {
        self.rows.with_value(|rows| rows.get(index).cloned())
    }

    /// Where the bar's row `index` is in the group's queue.
    pub fn group_index(self, index: usize) -> Option<usize> {
        let entry = self.row(index)?;
        self.update.with_value(|update| {
            update
                .as_ref()?
                .entries
                .iter()
                .position(|queued| queued.playlist_item_id == entry)
        })
    }
}

/// The bar's queue for `update`: its tracks in order (other items left
/// out), the playing one current; and each row's queue entry.
fn mirror(
    update: &QueueUpdate,
    known: &HashMap<String, Option<QueueEntry>>,
    history: Vec<QueueEntry>,
) -> (MusicQueue, Vec<String>) {
    let mut entries = Vec::new();
    let mut rows = Vec::new();
    let mut current = 0;
    for (index, queued) in update.entries.iter().enumerate() {
        let Some(Some(entry)) = known.get(&queued.item_id) else {
            continue;
        };
        if update.playing_index == Some(index) {
            current = entries.len();
        }
        entries.push(entry.clone());
        rows.push(queued.playlist_item_id.clone());
    }
    let mut queue = MusicQueue::new(entries, current);
    queue.repeat = update.repeat;
    // The shuffle button shows "on" while an order is kept to go back to;
    // the group keeps it.
    queue.unshuffled = update.shuffled.then(Vec::new);
    queue.history = history;
    (queue, rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::group_message::QueueEntry as Queued;
    use crate::music_queue::Repeat;
    use crate::utc_time::UtcTime;

    fn track(id: &str) -> QueueEntry {
        QueueEntry {
            id: id.to_owned(),
            name: id.to_uppercase(),
            artists: String::new(),
            album: String::new(),
            image: None,
            seconds: 180.0,
            has_lyrics: None,
            gain: None,
            album_id: None,
        }
    }

    #[test]
    fn the_bar_shows_the_groups_tracks() {
        let update = QueueUpdate {
            reason: "NewPlaylist".to_owned(),
            last_update: UtcTime(0.0),
            entries: ["a", "film", "b"]
                .iter()
                .map(|id| Queued {
                    item_id: (*id).to_owned(),
                    playlist_item_id: format!("e-{id}"),
                })
                .collect(),
            playing_index: Some(2),
            start_position_ticks: 0,
            is_playing: true,
            shuffled: true,
            repeat: Repeat::All,
        };
        let known = HashMap::from([
            ("a".to_owned(), Some(track("a"))),
            ("film".to_owned(), None),
            ("b".to_owned(), Some(track("b"))),
        ]);
        let (queue, rows) = mirror(&update, &known, Vec::new());
        assert_eq!(queue.entries, vec![track("a"), track("b")], "tracks only");
        assert_eq!(queue.current, 1, "b plays");
        assert_eq!(rows, vec!["e-a".to_owned(), "e-b".to_owned()]);
        assert_eq!(queue.repeat, Repeat::All);
        assert!(queue.unshuffled.is_some(), "shown as shuffled");
    }
}
