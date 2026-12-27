//! `MusicQueue`: what the music player plays (ADR 0035), kept in the
//! browser's local storage per user so that it survives a reload; a
//! `foxden-music` cookie tells the server to render the player on every page
//! while there is one. Pages hand the player `QueueEntry` lists in their
//! buttons' `data-music-play` / `data-music-queue` attributes.

use leptos::serde_json;
use serde::Deserialize;
use serde::Serialize;
use web_sys::Storage;

use crate::browser_cookie;

/// The cookie telling the server that this browser has a queue.
pub const MUSIC_COOKIE: &str = "foxden-music";

/// One track, with what the bar shows of it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueueEntry {
    pub id: String,
    pub name: String,
    /// The artists, joined for display.
    pub artists: String,
    pub album: String,
    /// The cover's address, relative to `<base href>`.
    pub image: Option<String>,
    pub seconds: f64,
    /// Whether it has lyrics (`HasLyrics`); unknown in queues kept
    /// before P22e.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_lyrics: Option<bool>,
    /// Its `NormalizationGain` in decibels, when the server measured it
    /// (`MusicGain`; unknown in queues kept before P23.8j2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gain: Option<f32>,
    /// Its album, for the album's gain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album_id: Option<String>,
}

/// What happens after the last track, or after each.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Repeat {
    #[default]
    Off,
    All,
    One,
}

impl Repeat {
    /// The next mode of the repeat button: off, all, one.
    #[must_use]
    pub fn cycled(self) -> Self {
        match self {
            Self::Off => Self::All,
            Self::All => Self::One,
            Self::One => Self::Off,
        }
    }
}

/// The most tracks the history keeps.
const HISTORY_LENGTH: usize = 50;

/// The queue, the track playing and where.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MusicQueue {
    pub entries: Vec<QueueEntry>,
    pub current: usize,
    /// Seconds into the current track.
    pub position: f64,
    #[serde(default)]
    pub repeat: Repeat,
    /// The order before shuffling, while shuffled.
    #[serde(default)]
    pub unshuffled: Option<Vec<QueueEntry>>,
    /// What played, the latest first.
    #[serde(default)]
    pub history: Vec<QueueEntry>,
}

impl MusicQueue {
    /// `entries`, starting at `current` (clamped).
    pub fn new(entries: Vec<QueueEntry>, current: usize) -> Self {
        let current = current.min(entries.len().saturating_sub(1));
        Self {
            entries,
            current,
            ..Self::default()
        }
    }

    /// A new list to play, keeping the history and repeat mode.
    pub fn replace(&mut self, entries: Vec<QueueEntry>, current: usize) {
        let history = std::mem::take(&mut self.history);
        *self = Self {
            repeat: self.repeat,
            history,
            ..Self::new(entries, current)
        };
    }

    /// `entries` to play right after the current track (while shuffled,
    /// also after it in the order unshuffling puts back).
    pub fn insert_next(&mut self, entries: Vec<QueueEntry>) {
        if let Some(original) = &mut self.unshuffled {
            let playing = self.entries.get(self.current).map(|entry| &entry.id);
            let at = original
                .iter()
                .position(|entry| Some(&entry.id) == playing)
                .map_or(original.len(), |index| index + 1);
            original.splice(at..at, entries.iter().cloned());
        }
        let at = if self.entries.is_empty() {
            0
        } else {
            self.current + 1
        };
        self.entries.splice(at..at, entries);
    }

    /// `entries` at the end (of the unshuffled order too).
    pub fn append(&mut self, entries: Vec<QueueEntry>) {
        if let Some(original) = &mut self.unshuffled {
            original.extend(entries.iter().cloned());
        }
        self.entries.extend(entries);
    }

    /// Removes entry `index` (not the current one), from the unshuffled
    /// order too.
    pub fn remove(&mut self, index: usize) {
        if index == self.current || index >= self.entries.len() {
            return;
        }
        let removed = self.entries.remove(index);
        if index < self.current {
            self.current -= 1;
        }
        if let Some(original) = &mut self.unshuffled
            && let Some(at) = original.iter().position(|entry| entry.id == removed.id)
        {
            original.remove(at);
        }
    }

    /// Moves entry `from` to `to`, the current track staying current.
    pub fn move_entry(&mut self, from: usize, to: usize) {
        let length = self.entries.len();
        if from >= length || to >= length || from == to {
            return;
        }
        let entry = self.entries.remove(from);
        self.entries.insert(to, entry);
        self.current = if self.current == from {
            to
        } else if from < self.current && to >= self.current {
            self.current - 1
        } else if from > self.current && to <= self.current {
            self.current + 1
        } else {
            self.current
        };
    }

    /// The entry after the current one, wrapping round when repeating all.
    pub fn following(&self) -> Option<usize> {
        if self.current + 1 < self.entries.len() {
            Some(self.current + 1)
        } else if self.repeat == Repeat::All && !self.entries.is_empty() {
            Some(0)
        } else {
            None
        }
    }

    /// The current track started: it goes first in the history.
    pub fn record_played(&mut self) {
        let Some(entry) = self.current_entry().cloned() else {
            return;
        };
        if self.history.first().is_some_and(|last| last.id == entry.id) {
            return;
        }
        self.history.insert(0, entry);
        self.history.truncate(HISTORY_LENGTH);
    }

    /// Shuffles what follows the current track (`random` gives numbers in
    /// [0, 1)), or puts the original order back.
    pub fn set_shuffle(&mut self, on: bool, mut random: impl FnMut() -> f64) {
        if on == self.unshuffled.is_some() {
            return;
        }
        if on {
            self.unshuffled = Some(self.entries.clone());
            let start = (self.current + 1).min(self.entries.len());
            let upcoming = &mut self.entries[start..];
            // Fisher-Yates.
            for last in (1..upcoming.len()).rev() {
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    clippy::cast_precision_loss,
                    reason = "an index below a small length"
                )]
                let pick = ((random() * (last + 1) as f64) as usize).min(last);
                upcoming.swap(last, pick);
            }
        } else if let Some(original) = self.unshuffled.take() {
            let playing = self.current_entry().map(|entry| entry.id.clone());
            self.current = original
                .iter()
                .position(|entry| Some(&entry.id) == playing.as_ref())
                .unwrap_or(0);
            self.entries = original;
        }
    }

    pub fn current_entry(&self) -> Option<&QueueEntry> {
        self.entries.get(self.current)
    }

    /// The queue kept for `user_id`, if any.
    pub fn load(user_id: &str) -> Option<Self> {
        let text = local_storage()?.get_item(&storage_key(user_id)).ok()??;
        serde_json::from_str::<Self>(&text)
            .ok()
            .filter(|queue| !queue.entries.is_empty())
    }

    /// Keeps the queue for `user_id` (or forgets it when empty), and sets
    /// or clears the cookie under `cookie_path`.
    pub fn save(&self, user_id: &str, cookie_path: &str) {
        let Some(storage) = local_storage() else {
            return;
        };
        let key = storage_key(user_id);
        if self.entries.is_empty() {
            drop(storage.remove_item(&key));
            browser_cookie::set(&format!(
                "{MUSIC_COOKIE}=; Path={cookie_path}; Max-Age=0; SameSite=Lax"
            ));
        } else if let Ok(text) = serde_json::to_string(self) {
            drop(storage.set_item(&key, &text));
            browser_cookie::set(&format!(
                "{MUSIC_COOKIE}=1; Path={cookie_path}; Max-Age=31536000; SameSite=Lax"
            ));
        }
    }
}

fn storage_key(user_id: &str) -> String {
    format!("foxden-music-queue-{user_id}")
}

fn local_storage() -> Option<Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str) -> QueueEntry {
        QueueEntry {
            id: id.to_owned(),
            name: String::new(),
            artists: String::new(),
            album: String::new(),
            image: None,
            seconds: 60.0,
            has_lyrics: None,
            gain: None,
            album_id: None,
        }
    }

    fn ids(queue: &MusicQueue) -> String {
        let names: Vec<&str> = queue
            .entries
            .iter()
            .map(|entry| entry.id.as_str())
            .collect();
        format!("{}@{}", names.join(""), queue.current)
    }

    #[test]
    fn entries_go_next_last_and_move_round_the_current_one() {
        let mut queue = MusicQueue::new(vec![entry("a"), entry("b"), entry("c")], 1);
        queue.insert_next(vec![entry("x")]);
        assert_eq!(ids(&queue), "abxc@1", "after the current one");
        queue.append(vec![entry("y")]);
        assert_eq!(ids(&queue), "abxcy@1");
        queue.move_entry(4, 0);
        assert_eq!(ids(&queue), "yabxc@2", "moved before the current one");
        queue.move_entry(2, 4);
        assert_eq!(ids(&queue), "yaxcb@4", "the current one moved");
        queue.remove(0);
        assert_eq!(ids(&queue), "axcb@3");
        queue.remove(3);
        assert_eq!(ids(&queue), "axcb@3", "the current one stays");
    }

    #[test]
    fn repeat_all_wraps_round_and_history_keeps_the_latest_first() {
        let mut queue = MusicQueue::new(vec![entry("a"), entry("b")], 1);
        assert_eq!(queue.following(), None);
        queue.repeat = queue.repeat.cycled();
        assert_eq!(queue.repeat, Repeat::All);
        assert_eq!(queue.following(), Some(0));
        queue.record_played();
        queue.record_played();
        queue.current = 0;
        queue.record_played();
        let history: Vec<&str> = queue
            .history
            .iter()
            .map(|entry| entry.id.as_str())
            .collect();
        assert_eq!(history, ["a", "b"], "no repeat of the same track");
    }

    #[test]
    fn shuffling_keeps_the_current_track_and_can_be_undone() {
        let mut queue = MusicQueue::new(vec![entry("a"), entry("b"), entry("c"), entry("d")], 1);
        queue.set_shuffle(true, || 0.0);
        assert_eq!(ids(&queue), "abdc@1", "only what follows is shuffled");
        queue.current = 3;
        queue.set_shuffle(false, || 0.0);
        assert_eq!(ids(&queue), "abcd@2", "back in order on the same track");
    }

    #[test]
    fn edits_while_shuffled_stay_when_unshuffled() {
        let mut queue = MusicQueue::new(vec![entry("a"), entry("b"), entry("c"), entry("d")], 1);
        queue.set_shuffle(true, || 0.0);
        assert_eq!(ids(&queue), "abdc@1");
        queue.insert_next(vec![entry("x")]);
        queue.append(vec![entry("y")]);
        queue.remove(3);
        assert_eq!(ids(&queue), "abxcy@1");
        queue.current = 2;
        queue.set_shuffle(false, || 0.0);
        assert_eq!(
            ids(&queue),
            "abxcy@2",
            "x and y kept, d not back, still on x"
        );
    }

    #[test]
    fn a_queue_starts_within_its_entries() {
        let queue = MusicQueue::new(vec![entry("a"), entry("b")], 5);
        assert_eq!(queue.current, 1, "clamped to the last");
        assert_eq!(queue.following(), None, "the last has none after it");
        let queue = MusicQueue::new(vec![entry("a"), entry("b")], 0);
        assert_eq!(queue.following(), Some(1), "b follows a");
        assert_eq!(MusicQueue::new(Vec::new(), 3).current, 0, "empty");
    }
}
