//! `SegmentSkipper`: what the player does in a media segment, per type
//! and as the viewer chose (jellyfin-web's `MediaSegmentManager`): offer
//! a "Skip Intro" button, skip by itself, or nothing. The choice is kept
//! in the browser under jellyfin-web's key (`{userId}-segmentTypeAction__
//! {Type}`); intros and outros ask by default. P15.12's settings page
//! writes it.

use leptos::prelude::*;

use crate::player::SkipSegment;

/// A segment shorter than this is never skipped by itself (as
/// jellyfin-web: a stream change for less is slow).
const MINIMUM_SKIP_SECONDS: f64 = 1.0;

/// A segment shorter than this offers no button.
const MINIMUM_PROMPT_SECONDS: f64 = 3.0;

/// What to do in a segment of one type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SegmentAction {
    None,
    AskToSkip,
    Skip,
}

impl SegmentAction {
    /// The viewer's choice for `kind`, else jellyfin-web's default.
    fn chosen(user_id: &str, kind: &str) -> Self {
        let stored = web_sys::window()
            .and_then(|window| window.local_storage().ok().flatten())
            .and_then(|storage| {
                let key = format!("{user_id}-segmentTypeAction__{kind}");
                storage.get_item(&key).ok().flatten()
            });
        stored
            .as_deref()
            .and_then(Self::from_key)
            .unwrap_or_else(|| Self::default_for(kind))
    }

    fn from_key(key: &str) -> Option<Self> {
        match key {
            "None" => Some(Self::None),
            "AskToSkip" => Some(Self::AskToSkip),
            "Skip" => Some(Self::Skip),
            _ => None,
        }
    }

    fn default_for(kind: &str) -> Self {
        if matches!(kind, "Intro" | "Outro") {
            Self::AskToSkip
        } else {
            Self::None
        }
    }
}

/// The skipper's state; all `Copy`.
#[derive(Debug, Clone, Copy)]
pub struct SegmentSkipper {
    /// The segment whose button shows, by index.
    pub offered: RwSignal<Option<usize>>,
    /// The segment last acted on, so that each entry acts once.
    current: StoredValue<Option<usize>>,
    last_position: StoredValue<f64>,
}

impl Default for SegmentSkipper {
    fn default() -> Self {
        Self::new()
    }
}

impl SegmentSkipper {
    pub fn new() -> Self {
        Self {
            offered: RwSignal::new(None),
            current: StoredValue::new(None),
            last_position: StoredValue::new(-1.0),
        }
    }

    /// Playback is at `position`: offers or skips the segment it is in.
    /// Returns where to seek when the segment is skipped by itself.
    pub fn at(self, position: f64, segments: &[SkipSegment], user_id: &str) -> Option<f64> {
        let previous = self.last_position.get_value();
        self.last_position.set_value(position);
        let inside = segments.iter().position(|segment| {
            position >= segment.start_seconds && position < segment.end_seconds
        });
        if inside == self.current.get_value() {
            return None;
        }
        self.current.set_value(inside);
        self.offered.set(None);
        let index = inside?;
        let segment = &segments[index];
        let length = segment.end_seconds - segment.start_seconds;
        match SegmentAction::chosen(user_id, &segment.kind) {
            // Not when the viewer seeked back into it (as jellyfin-web).
            SegmentAction::Skip
                if previous <= segment.start_seconds + 0.5 && length >= MINIMUM_SKIP_SECONDS =>
            {
                Some(segment.end_seconds)
            }
            SegmentAction::AskToSkip if length >= MINIMUM_PROMPT_SECONDS => {
                self.offered.set(Some(index));
                None
            }
            _ => None,
        }
    }

    /// A new media: nothing acted on yet.
    pub fn reset(self) {
        self.current.set_value(None);
        self.last_position.set_value(-1.0);
        self.offered.set(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intros_and_outros_ask_by_default() {
        assert_eq!(
            SegmentAction::default_for("Intro"),
            SegmentAction::AskToSkip
        );
        assert_eq!(
            SegmentAction::default_for("Outro"),
            SegmentAction::AskToSkip
        );
        assert_eq!(SegmentAction::default_for("Recap"), SegmentAction::None);
        assert_eq!(SegmentAction::from_key("Skip"), Some(SegmentAction::Skip));
        assert_eq!(SegmentAction::from_key("skip"), None, "keys are exact");
    }
}
