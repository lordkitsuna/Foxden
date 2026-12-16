//! `SleepTimer`: stops playback after a number of episodes (ours, ADR
//! 0038): the episodes still to play, the current one included, kept per
//! tab in session storage (`rssleeptimer`) so that it follows the page
//! change to the next episode. Compiled on the server too, where nothing
//! is stored.

use leptos::prelude::*;

/// The choices offered: after this episode, after 2 to 5.
pub const CHOICES: [u32; 5] = [1, 2, 3, 4, 5];

/// Where the count is kept.
const STORAGE_KEY: &str = "rssleeptimer";

/// What the end of an episode does under the timer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AtEnd {
    /// No timer, or episodes left: the next one may play.
    Continue,
    /// The timer ran out: nothing more plays.
    Stop,
}

/// The timer's count; `Copy`.
#[derive(Debug, Clone, Copy)]
pub struct SleepTimer {
    /// Episodes still to play, this one included; `None` when off.
    pub remaining: RwSignal<Option<u32>>,
}

impl Default for SleepTimer {
    fn default() -> Self {
        Self::new()
    }
}

impl SleepTimer {
    pub fn new() -> Self {
        Self {
            remaining: RwSignal::new(None),
        }
    }

    /// Reads the tab's timer (in the browser, after hydration).
    pub fn restore(self) {
        let stored =
            session_storage().and_then(|storage| storage.get_item(STORAGE_KEY).ok().flatten());
        self.remaining.set(parse(stored.as_deref()));
    }

    /// Sets the timer to `episodes` (this one included), or turns it off.
    pub fn set(self, episodes: Option<u32>) {
        let episodes = episodes.filter(|count| *count > 0);
        self.remaining.set(episodes);
        store(episodes);
    }

    /// Whether this episode is the last one the timer allows.
    pub fn ends_here(self) -> bool {
        self.remaining.get_untracked() == Some(1)
    }

    /// This episode ended: whether the next may play; the count moves on.
    pub fn episode_ended(self) -> AtEnd {
        let (at_end, left) = count_down(self.remaining.get_untracked());
        self.set(left);
        at_end
    }

    /// The viewer moved to the next episode themselves: it plays, and
    /// uses one episode (the last one ends the timer).
    pub fn moved_on(self) {
        let (_, left) = count_down(self.remaining.get_untracked());
        self.set(left);
    }
}

/// What an episode's end does with `remaining` episodes, and what is
/// left after it.
fn count_down(remaining: Option<u32>) -> (AtEnd, Option<u32>) {
    match remaining {
        None => (AtEnd::Continue, None),
        Some(0 | 1) => (AtEnd::Stop, None),
        Some(count) => (AtEnd::Continue, Some(count - 1)),
    }
}

/// A stored count; anything else is no timer.
fn parse(stored: Option<&str>) -> Option<u32> {
    stored
        .and_then(|text| text.trim().parse::<u32>().ok())
        .filter(|count| *count > 0)
}

fn store(episodes: Option<u32>) {
    let Some(storage) = session_storage() else {
        return;
    };
    match episodes {
        Some(count) => drop(storage.set_item(STORAGE_KEY, &count.to_string())),
        None => drop(storage.remove_item(STORAGE_KEY)),
    }
}

fn session_storage() -> Option<web_sys::Storage> {
    web_sys::window()?.session_storage().ok().flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_end_uses_one_episode() {
        assert_eq!(count_down(None), (AtEnd::Continue, None), "no timer");
        assert_eq!(count_down(Some(3)), (AtEnd::Continue, Some(2)));
        assert_eq!(count_down(Some(2)), (AtEnd::Continue, Some(1)));
        assert_eq!(count_down(Some(1)), (AtEnd::Stop, None), "the last one");
    }

    #[test]
    fn only_counts_are_read_back() {
        assert_eq!(parse(Some("2")), Some(2));
        assert_eq!(parse(Some("0")), None);
        assert_eq!(parse(Some("soon")), None);
        assert_eq!(parse(None), None);
    }
}
