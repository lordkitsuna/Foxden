//! `UpNext`: the card offering the next episode near the end of one
//! (jellyfin-web's `upNextDialog`): it shows when the outro starts, or
//! 30 to 40 s before the end of an episode of ten minutes or more without
//! one, and counts down to the end, where the next episode plays unless
//! the viewer hid the card.

use leptos::prelude::*;

use crate::player::SkipSegment;

/// The shortest run time that shows the card without an outro (as
/// jellyfin-web: ten minutes).
const MINIMUM_RUN_TIME_SECONDS: f64 = 600.0;

/// The card's state; all `Copy`.
#[derive(Debug, Clone, Copy)]
pub struct UpNext {
    pub shown: RwSignal<bool>,
    /// Whole seconds until the next episode plays.
    pub remaining: RwSignal<u32>,
    /// Hidden by the viewer: the episode ends without playing the next.
    pub dismissed: RwSignal<bool>,
}

impl Default for UpNext {
    fn default() -> Self {
        Self::new()
    }
}

impl UpNext {
    pub fn new() -> Self {
        Self {
            shown: RwSignal::new(false),
            remaining: RwSignal::new(0),
            dismissed: RwSignal::new(false),
        }
    }

    /// Playback is at `position` of `duration` seconds.
    pub fn at(self, position: f64, duration: f64, segments: &[SkipSegment]) {
        let left = (duration - position).max(0.0);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a clamped number of seconds"
        )]
        self.remaining.set(left.round() as u32);
        let wanted = !self.dismissed.get_untracked() && shows_at(position, duration, segments);
        if wanted != self.shown.get_untracked() {
            self.shown.set(wanted);
        }
    }

    /// The viewer hid the card.
    pub fn dismiss(self) {
        self.dismissed.set(true);
        self.shown.set(false);
    }

    /// Whether the episode's end should play the next one.
    pub fn plays_next(self) -> bool {
        !self.dismissed.get_untracked()
    }
}

/// Whether the card shows at `position`: in the outro, or near the end of
/// a long episode (jellyfin-web's `showComingUpNextIfNeeded`).
fn shows_at(position: f64, duration: f64, segments: &[SkipSegment]) -> bool {
    let in_outro = segments
        .iter()
        .any(|segment| segment.kind == "Outro" && position >= segment.start_seconds);
    if in_outro {
        return true;
    }
    let lead = if duration >= 3000.0 {
        40.0
    } else if duration >= 2400.0 {
        35.0
    } else {
        30.0
    };
    duration >= MINIMUM_RUN_TIME_SECONDS && duration - position <= lead
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outro(start: f64) -> SkipSegment {
        SkipSegment {
            kind: "Outro".to_owned(),
            start_seconds: start,
            end_seconds: start + 60.0,
            label: String::new(),
        }
    }

    #[test]
    fn the_outro_or_the_last_half_minute_shows_it() {
        assert!(shows_at(150.0, 180.0, &[outro(150.0)]), "in the outro");
        assert!(!shows_at(149.0, 180.0, &[outro(150.0)]), "before it");
        assert!(!shows_at(170.0, 180.0, &[]), "short episodes need an outro");
        assert!(shows_at(1300.0, 1320.0, &[]), "20 s left of 22 min");
        assert!(!shows_at(1280.0, 1320.0, &[]), "40 s left of 22 min");
        assert!(shows_at(2965.0, 3000.0, &[]), "40 s lead for 50 min");
    }
}
