//! `PlayQueue`: a group's playlist (Jellyfin's `PlayQueueManager`). Items
//! keep their order in a sorted list; shuffling keeps a second, shuffled
//! list with the playing item first. A playlist holds at most
//! [`MAX_QUEUE_LENGTH`] entries.

use std::collections::HashSet;

use foxden_core::ItemId;
use uuid::Uuid;

use crate::Ticks;

/// The most entries a playlist holds: a request past it is cut short
/// (Jellyfin keeps any number, and every change and message walks the
/// whole list while the groups are locked).
pub const MAX_QUEUE_LENGTH: usize = 10_000;

/// One entry of the playlist; the same item may be queued twice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PlaylistItemId(Uuid);

impl PlaylistItemId {
    #[must_use]
    pub fn new_random() -> Self {
        Self(Uuid::new_v4())
    }

    #[must_use]
    pub const fn from_uuid(id: Uuid) -> Self {
        Self(id)
    }

    #[must_use]
    pub const fn as_uuid(self) -> Uuid {
        self.0
    }
}

/// A library item to queue, with its length when known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QueuedItem {
    pub item_id: ItemId,
    pub run_time: Option<Ticks>,
}

/// An entry of the playlist.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QueueEntry {
    pub item_id: ItemId,
    pub playlist_item_id: PlaylistItemId,
    pub run_time: Option<Ticks>,
}

/// `GroupRepeatMode`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RepeatMode {
    One,
    All,
    #[default]
    None,
}

/// `GroupShuffleMode`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ShuffleMode {
    #[default]
    Sorted,
    Shuffle,
}

/// `GroupQueueMode`: at the end, or after the playing item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueMode {
    Queue,
    QueueNext,
}

/// The playlist and what plays.
#[derive(Debug, Clone, Default)]
pub struct PlayQueue {
    sorted: Vec<QueueEntry>,
    shuffled: Vec<QueueEntry>,
    playing: Option<usize>,
    shuffle_mode: ShuffleMode,
    repeat_mode: RepeatMode,
}

impl PlayQueue {
    /// The playlist in playing order.
    #[must_use]
    pub fn entries(&self) -> &[QueueEntry] {
        match self.shuffle_mode {
            ShuffleMode::Sorted => &self.sorted,
            ShuffleMode::Shuffle => &self.shuffled,
        }
    }

    fn entries_mut(&mut self) -> &mut Vec<QueueEntry> {
        match self.shuffle_mode {
            ShuffleMode::Sorted => &mut self.sorted,
            ShuffleMode::Shuffle => &mut self.shuffled,
        }
    }

    /// The playing entry's index in [`entries`](Self::entries).
    #[must_use]
    pub const fn playing_index(&self) -> Option<usize> {
        self.playing
    }

    #[must_use]
    pub fn playing(&self) -> Option<&QueueEntry> {
        self.playing.and_then(|index| self.entries().get(index))
    }

    #[must_use]
    pub fn playing_id(&self) -> Option<PlaylistItemId> {
        self.playing().map(|entry| entry.playlist_item_id)
    }

    #[must_use]
    pub const fn shuffle_mode(&self) -> ShuffleMode {
        self.shuffle_mode
    }

    #[must_use]
    pub const fn repeat_mode(&self) -> RepeatMode {
        self.repeat_mode
    }

    /// `Reset` + `SetPlaylist` + `SetPlayingItemByIndex`: a new playlist,
    /// sorted, without repeat, of the first [`MAX_QUEUE_LENGTH`] items.
    /// False (and nothing changed) when it is empty or `index` is outside
    /// it.
    pub fn replace(&mut self, items: &[QueuedItem], index: usize) -> bool {
        let items = &items[..items.len().min(MAX_QUEUE_LENGTH)];
        if index >= items.len() {
            return false;
        }
        *self = Self {
            sorted: new_entries(items),
            playing: Some(index),
            ..Self::default()
        };
        true
    }

    /// `Queue` and `QueueNext`, as many of `items` as the playlist has
    /// room for ([`MAX_QUEUE_LENGTH`]); false when none was added.
    pub fn add(&mut self, items: &[QueuedItem], mode: QueueMode) -> bool {
        let room = MAX_QUEUE_LENGTH.saturating_sub(self.sorted.len());
        let items = &items[..items.len().min(room)];
        if items.is_empty() {
            return false;
        }
        let entries = new_entries(items);
        match mode {
            QueueMode::Queue => {
                self.sorted.extend_from_slice(&entries);
                if self.shuffle_mode == ShuffleMode::Shuffle {
                    self.shuffled.extend_from_slice(&entries);
                }
            }
            QueueMode::QueueNext => {
                let after = self.playing.map_or(0, |index| index + 1);
                if self.shuffle_mode == ShuffleMode::Shuffle {
                    let sorted_after = self
                        .playing()
                        .and_then(|playing| self.sorted.iter().position(|entry| entry == playing))
                        .map_or(0, |index| index + 1);
                    self.sorted
                        .splice(sorted_after..sorted_after, entries.iter().copied());
                    let after = after.min(self.shuffled.len());
                    self.shuffled.splice(after..after, entries);
                } else {
                    let after = after.min(self.sorted.len());
                    self.sorted.splice(after..after, entries);
                }
            }
        }
        true
    }

    /// `SetPlayingItemByPlaylistId`: false (nothing playing then) for an
    /// entry not in the playlist.
    pub fn play_entry(&mut self, id: PlaylistItemId) -> bool {
        self.playing = self
            .entries()
            .iter()
            .position(|entry| entry.playlist_item_id == id);
        self.playing.is_some()
    }

    /// `ClearPlaylist`: everything, or everything but the playing entry.
    pub fn clear(&mut self, clear_playing: bool) {
        let playing = self.playing().copied();
        self.sorted.clear();
        self.shuffled.clear();
        self.playing = None;
        if let Some(playing) = playing.filter(|_| !clear_playing) {
            self.sorted.push(playing);
            if self.shuffle_mode == ShuffleMode::Shuffle {
                self.shuffled.push(playing);
            }
            self.playing = Some(0);
        }
    }

    /// `RemoveFromPlaylist`: true when the playing entry was removed; the
    /// nearest one before it that stays plays then (the first, or none, if
    /// none stays before it). Jellyfin steps its index back by one, which
    /// lands on the wrong entry (or past the end) when entries before the
    /// playing one go too.
    pub fn remove(&mut self, ids: &[PlaylistItemId]) -> bool {
        // A set: each entry is looked up once, whatever the number of ids.
        let ids: HashSet<PlaylistItemId> = ids.iter().copied().collect();
        let playing = self.playing().copied();
        let before = self.playing.and_then(|index| {
            self.entries()
                .get(..index)?
                .iter()
                .rev()
                .find(|entry| !ids.contains(&entry.playlist_item_id))
                .map(|entry| entry.playlist_item_id)
        });
        self.sorted
            .retain(|entry| !ids.contains(&entry.playlist_item_id));
        self.shuffled
            .retain(|entry| !ids.contains(&entry.playlist_item_id));
        let Some(playing) = playing else {
            return false;
        };
        if ids.contains(&playing.playlist_item_id) {
            match before {
                Some(before) => {
                    self.play_entry(before);
                }
                None => self.playing = (!self.entries().is_empty()).then_some(0),
            }
            return true;
        }
        self.play_entry(playing.playlist_item_id);
        false
    }

    /// `MovePlaylistItem`: false for an entry not in the playlist.
    pub fn move_entry(&mut self, id: PlaylistItemId, new_index: usize) -> bool {
        let playing = self.playing_id();
        let entries = self.entries_mut();
        let Some(old_index) = entries
            .iter()
            .position(|entry| entry.playlist_item_id == id)
        else {
            return false;
        };
        let entry = entries.remove(old_index);
        let new_index = new_index.min(entries.len());
        entries.insert(new_index, entry);
        self.playing = playing.and_then(|playing| {
            self.entries()
                .iter()
                .position(|entry| entry.playlist_item_id == playing)
        });
        true
    }

    pub fn set_repeat_mode(&mut self, mode: RepeatMode) {
        self.repeat_mode = mode;
    }

    /// `SetShuffleMode`: shuffling puts the playing entry first.
    pub fn set_shuffle_mode(&mut self, mode: ShuffleMode) {
        match mode {
            ShuffleMode::Shuffle => self.shuffle(),
            ShuffleMode::Sorted => self.restore_order(),
        }
    }

    fn shuffle(&mut self) {
        let playing = self.playing().copied();
        let mut shuffled = self.entries().to_vec();
        if let Some(index) = self.playing {
            shuffled.remove(index);
        }
        shuffle_in_place(&mut shuffled);
        if let Some(playing) = playing {
            shuffled.insert(0, playing);
            self.playing = Some(0);
        }
        self.shuffled = shuffled;
        self.shuffle_mode = ShuffleMode::Shuffle;
    }

    fn restore_order(&mut self) {
        let playing = self.playing().copied();
        self.shuffled.clear();
        self.shuffle_mode = ShuffleMode::Sorted;
        if let Some(playing) = playing {
            self.playing = self.sorted.iter().position(|entry| *entry == playing);
        }
    }

    /// `Next`: false at the end without repeat (the last entry stays).
    pub fn play_next(&mut self) -> bool {
        self.step(Step::Forward)
    }

    /// `Previous`: false at the start without repeat.
    pub fn play_previous(&mut self) -> bool {
        self.step(Step::Back)
    }

    fn step(&mut self, step: Step) -> bool {
        let Some(index) = self.playing else {
            return false;
        };
        if self.repeat_mode == RepeatMode::One {
            return true;
        }
        let count = self.entries().len();
        let wraps = self.repeat_mode == RepeatMode::All;
        let next = match step {
            Step::Forward if index + 1 < count => Some(index + 1),
            Step::Forward if wraps && count > 0 => Some(0),
            Step::Back if index > 0 => Some(index - 1),
            Step::Back if wraps && count > 0 => Some(count - 1),
            Step::Forward | Step::Back => None,
        };
        match next {
            Some(next) => {
                self.playing = Some(next);
                true
            }
            None => false,
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Step {
    Forward,
    Back,
}

fn new_entries(items: &[QueuedItem]) -> Vec<QueueEntry> {
    let mut entries = Vec::with_capacity(items.len());
    for item in items {
        entries.push(QueueEntry {
            item_id: item.item_id,
            playlist_item_id: PlaylistItemId::new_random(),
            run_time: item.run_time,
        });
    }
    entries
}

/// Fisher-Yates with random bits from version 4 UUIDs.
fn shuffle_in_place(entries: &mut [QueueEntry]) {
    for last in (1..entries.len()).rev() {
        let random = Uuid::new_v4().as_u128();
        let bound = u128::try_from(last + 1).expect("a slice length fits in u128");
        let pick = usize::try_from(random % bound).expect("below a slice length");
        entries.swap(last, pick);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(count: u8) -> Vec<QueuedItem> {
        let mut items = Vec::new();
        for number in 0..count {
            items.push(QueuedItem {
                item_id: ItemId::from_uuid(Uuid::from_u128(u128::from(number) + 1)),
                run_time: None,
            });
        }
        items
    }

    fn numbers(queue: &PlayQueue) -> Vec<u128> {
        let mut numbers = Vec::new();
        for entry in queue.entries() {
            numbers.push(entry.item_id.as_uuid().as_u128());
        }
        numbers
    }

    #[test]
    fn steps_follow_the_repeat_mode() {
        let mut queue = PlayQueue::default();
        assert!(queue.replace(&items(3), 2), "a valid index");
        assert!(!queue.play_next(), "the end without repeat");
        assert_eq!(queue.playing_index(), Some(2));
        queue.set_repeat_mode(RepeatMode::All);
        assert!(queue.play_next(), "repeat wraps");
        assert_eq!(queue.playing_index(), Some(0));
        assert!(queue.play_previous(), "and back");
        assert_eq!(queue.playing_index(), Some(2));
        assert!(!queue.replace(&items(3), 3), "an index past the end");
        assert_eq!(queue.repeat_mode(), RepeatMode::All, "nothing changed");
    }

    #[test]
    fn queueing_next_goes_after_the_playing_entry() {
        let mut queue = PlayQueue::default();
        queue.replace(&items(3), 0);
        let mut more = items(5);
        more.drain(..3);
        queue.add(&more, QueueMode::QueueNext);
        assert_eq!(numbers(&queue), [1, 4, 5, 2, 3]);
        queue.add(&items(1), QueueMode::Queue);
        assert_eq!(numbers(&queue), [1, 4, 5, 2, 3, 1]);
    }

    #[test]
    fn shuffling_keeps_the_playing_entry_first() {
        let mut queue = PlayQueue::default();
        queue.replace(&items(6), 3);
        let playing = queue.playing_id();
        queue.set_shuffle_mode(ShuffleMode::Shuffle);
        assert_eq!(queue.playing_index(), Some(0));
        assert_eq!(queue.playing_id(), playing);
        let mut sorted = numbers(&queue);
        sorted.sort_unstable();
        assert_eq!(sorted, [1, 2, 3, 4, 5, 6], "the same entries");
        queue.set_shuffle_mode(ShuffleMode::Sorted);
        assert_eq!(queue.playing_index(), Some(3), "back in place");
    }

    #[test]
    fn removing_the_playing_entry_plays_the_one_before() {
        let mut queue = PlayQueue::default();
        queue.replace(&items(3), 1);
        let second = queue.entries()[1].playlist_item_id;
        assert!(queue.remove(&[second]), "the playing entry");
        assert_eq!(queue.playing_index(), Some(0));
        let first = queue.entries()[0].playlist_item_id;
        assert!(queue.remove(&[first]), "the first one");
        assert_eq!(queue.playing_index(), Some(0), "the next then");
        let last = queue.entries()[0].playlist_item_id;
        assert!(queue.remove(&[last]), "the last one");
        assert_eq!(queue.playing(), None, "nothing left");
    }

    #[test]
    fn removing_entries_before_the_playing_one_too() {
        let mut queue = PlayQueue::default();
        queue.replace(&items(5), 3);
        let ids: Vec<PlaylistItemId> = queue
            .entries()
            .iter()
            .map(|entry| entry.playlist_item_id)
            .collect();
        assert!(queue.remove(&[ids[1], ids[2], ids[3]]), "the playing entry");
        assert_eq!(
            queue.playing_id(),
            Some(ids[0]),
            "the nearest one before it that stays"
        );
        queue.play_entry(ids[4]);
        assert!(queue.remove(&[ids[0], ids[4]]), "everything left");
        assert_eq!(queue.playing(), None, "nothing left");
    }

    fn many(count: usize) -> Vec<QueuedItem> {
        let mut items = Vec::with_capacity(count);
        for number in 0..count {
            let number = u128::try_from(number).expect("small") + 1;
            items.push(QueuedItem {
                item_id: ItemId::from_uuid(Uuid::from_u128(number)),
                run_time: None,
            });
        }
        items
    }

    #[test]
    fn the_playlist_is_bounded() {
        let mut queue = PlayQueue::default();
        assert!(
            queue.replace(&many(MAX_QUEUE_LENGTH + 5), 3),
            "a long playlist is cut short"
        );
        assert_eq!(queue.entries().len(), MAX_QUEUE_LENGTH);
        assert!(
            !queue.replace(&many(MAX_QUEUE_LENGTH + 5), MAX_QUEUE_LENGTH),
            "an index past the kept items"
        );
        assert!(!queue.add(&items(1), QueueMode::Queue), "no room left");
        assert!(!queue.add(&items(1), QueueMode::QueueNext), "no room left");
        assert_eq!(queue.entries().len(), MAX_QUEUE_LENGTH);
        let last = queue.entries()[MAX_QUEUE_LENGTH - 1].playlist_item_id;
        assert!(!queue.remove(&[last]), "not the playing entry");
        assert!(queue.add(&items(3), QueueMode::Queue), "room for one");
        assert_eq!(queue.entries().len(), MAX_QUEUE_LENGTH);
    }

    #[test]
    fn removing_many_entries_at_once() {
        let mut queue = PlayQueue::default();
        queue.replace(&many(MAX_QUEUE_LENGTH), MAX_QUEUE_LENGTH - 1);
        let mut ids = Vec::with_capacity(MAX_QUEUE_LENGTH);
        for entry in &queue.entries()[1..] {
            ids.push(entry.playlist_item_id);
        }
        ids.extend_from_within(..);
        let first = queue.entries()[0].playlist_item_id;
        assert!(queue.remove(&ids), "the playing entry went");
        assert_eq!(queue.entries().len(), 1);
        assert_eq!(queue.playing_id(), Some(first), "the one before stays");
    }

    #[test]
    fn moving_keeps_track_of_the_playing_entry() {
        let mut queue = PlayQueue::default();
        queue.replace(&items(3), 0);
        let first = queue.entries()[0].playlist_item_id;
        assert!(queue.move_entry(first, 10), "moved to the end");
        assert_eq!(numbers(&queue), [2, 3, 1]);
        assert_eq!(queue.playing_index(), Some(2));
        assert!(
            !queue.move_entry(PlaylistItemId::new_random(), 0),
            "unknown"
        );
    }
}
