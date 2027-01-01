//! `AudioOnlySwitch` (P37.3): a video playing when the page leaves the
//! screen (another app, the screen off) goes on as its sound alone,
//! which phones let play in the background; back on the screen, a card
//! offers the video again. An episode that plays next by itself keeps
//! the sound alone, carried to its player here (the module stays loaded
//! while navigation.js swaps pages); nothing is kept for longer.

use std::cell::RefCell;

use leptos::prelude::*;

/// The switch's state; all `Copy`.
#[derive(Debug, Clone, Copy)]
pub struct AudioOnlySwitch {
    /// The card offering the video again is shown.
    pub asking: RwSignal<bool>,
    /// The sound alone started because the page left the screen, not by
    /// the button.
    away: StoredValue<bool>,
}

impl Default for AudioOnlySwitch {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioOnlySwitch {
    #[must_use]
    pub fn new() -> Self {
        Self {
            asking: RwSignal::new(false),
            away: StoredValue::new(false),
        }
    }

    /// The sound alone started as the page left the screen.
    pub fn went_away(self) {
        self.away.set_value(true);
    }

    /// Back on the screen: ask, when the page leaving started the sound
    /// alone.
    pub fn came_back(self) {
        if self.away.get_value() {
            self.asking.set(true);
        }
    }

    /// The viewer answered, or chose with the button: no more asking.
    pub fn settle(self) {
        self.away.set_value(false);
        self.asking.set(false);
    }

    fn is_away(self) -> bool {
        self.away.get_value()
    }
}

/// The next episode's page and whether the page had left the screen.
struct Carried {
    href: String,
    away: bool,
}

thread_local! {
    static NEXT: RefCell<Option<Carried>> = const { RefCell::new(None) };
}

/// The episode at `href` plays next by itself while the sound alone
/// plays (`switch` says why): it plays the sound alone too.
pub fn carry(href: &str, switch: AudioOnlySwitch) {
    NEXT.with_borrow_mut(|next| {
        *next = Some(Carried {
            href: href.to_owned(),
            away: switch.is_away(),
        });
    });
}

/// Whether the player of `item_id` starts with the sound alone, and then
/// whether the page had left the screen (taken: only that player asks).
pub fn take(item_id: &str) -> Option<bool> {
    NEXT.with_borrow_mut(|next| {
        let carried = next.take()?;
        carried
            .href
            .trim_end_matches('/')
            .ends_with(item_id)
            .then_some(carried.away)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_next_episodes_player_takes_it() {
        let owner = Owner::new();
        owner.set();
        let switch = AudioOnlySwitch::new();
        switch.went_away();
        carry("web/item/abc", switch);
        assert_eq!(take("def"), None, "another item's player drops it");
        assert_eq!(take("abc"), None, "gone");
        carry("web/item/abc", AudioOnlySwitch::new());
        assert_eq!(take("abc"), Some(false), "by the button");
    }

    #[test]
    fn coming_back_asks_only_after_going_away() {
        let owner = Owner::new();
        owner.set();
        let switch = AudioOnlySwitch::new();
        switch.came_back();
        assert!(!switch.asking.get_untracked(), "the button's sound alone");
        switch.went_away();
        switch.came_back();
        assert!(switch.asking.get_untracked());
        switch.settle();
        assert!(!switch.asking.get_untracked());
    }
}
