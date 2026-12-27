//! `MusicDeck`: the music player's two `<audio>` elements (P15.10d, ADR
//! 0035). One plays; the other holds the next track, preloaded shortly
//! before the end, and takes over when the first ends (gapless) or, with
//! crossfade on, a few seconds before, the two volumes ramping across.
//! The crossfade length is the viewer's, kept in the browser. Each
//! element has its track's normalization gain behind it (`MusicGain`).

use leptos::html::Audio;
use leptos::prelude::*;
use web_sys::HtmlMediaElement;
use web_sys::Storage;

use crate::equalizer_chain::Profile;
use crate::media_play;
use crate::music_gain::MusicGain;
use crate::playback_info::PlaybackPlan;

/// Where the crossfade length is kept in the browser.
const CROSSFADE_KEY: &str = "foxden-music-crossfade";

/// The crossfade lengths offered, in seconds (0: off).
pub const CROSSFADES: [u32; 3] = [0, 3, 6];

/// The next track, loaded on the standby element.
#[derive(Debug, Clone, PartialEq)]
pub struct Preloaded {
    /// Its place in the queue.
    pub index: usize,
    /// Its track: the entry at `index` changes when the queue does.
    pub item_id: String,
    pub plan: PlaybackPlan,
}

/// The two elements' handles; all `Copy`.
#[derive(Debug, Clone, Copy)]
pub struct MusicDeck {
    pub elements: [NodeRef<Audio>; 2],
    /// Seconds of crossfade (0: off, gapless).
    pub crossfade: RwSignal<u32>,
    /// Which element plays (0 or 1).
    active: StoredValue<usize>,
    next: StoredValue<Option<Preloaded>>,
    /// The standby element is the previous track fading out.
    fading: StoredValue<bool>,
    /// The elements' normalization.
    pub gain: MusicGain,
}

impl Default for MusicDeck {
    fn default() -> Self {
        Self::new()
    }
}

impl MusicDeck {
    pub fn new() -> Self {
        Self {
            elements: [NodeRef::new(), NodeRef::new()],
            crossfade: RwSignal::new(0),
            active: StoredValue::new(0),
            next: StoredValue::new(None),
            fading: StoredValue::new(false),
            gain: MusicGain::new(),
        }
    }

    /// Element `which` (0 or 1).
    pub fn element(self, which: usize) -> Option<HtmlMediaElement> {
        let element = self.elements.get(which)?.get_untracked()?;
        Some(element.into())
    }

    /// Makes `profile` the equalizer's (`None`: none), for both elements.
    pub async fn set_equalizer(self, profile: Option<Profile>) {
        let elements = [self.element(0), self.element(1)];
        self.gain.set_equalizer(profile, elements).await;
    }

    /// Which element plays (0 or 1).
    pub fn active_index(self) -> usize {
        self.active.get_value()
    }

    pub fn is_active(self, which: usize) -> bool {
        self.active.get_value() == which
    }

    pub fn active(self) -> Option<HtmlMediaElement> {
        self.element(self.active.get_value())
    }

    fn standby(self) -> Option<HtmlMediaElement> {
        self.element(1 - self.active.get_value())
    }

    /// Whether queue entry `index`, track `item_id`, is the one loaded.
    pub fn has_next_at(self, index: usize, item_id: &str) -> bool {
        self.next.with_value(|next| {
            next.as_ref()
                .is_some_and(|next| next.index == index && next.item_id == item_id)
        })
    }

    /// Loads `next` on the standby element (it stays paused).
    pub fn preload(self, next: Preloaded) {
        if let Some(element) = self.standby() {
            self.stop_fade();
            element.set_preload("auto");
            element.set_src(&next.plan.url);
            element.load();
        }
        self.next.set_value(Some(next));
    }

    /// The standby element takes over with the next track and plays; the
    /// one that played fades out with crossfade, else stops.
    pub fn advance(self, volume: f64, fade: bool) -> Option<Preloaded> {
        let next = self.next.try_update_value(Option::take).flatten()?;
        self.stop_fade();
        self.active.set_value(1 - self.active.get_value());
        if let Some(element) = self.active() {
            element.set_volume(if fade { 0.0 } else { volume });
            media_play::play(&element);
        }
        if fade {
            self.fading.set_value(true);
        } else {
            self.stop_standby();
        }
        Some(next)
    }

    /// While fading: the new track at `progress` (0 to 1) of the fade.
    pub fn fade(self, progress: f64, volume: f64) {
        if !self.fading.get_value() {
            return;
        }
        let progress = progress.clamp(0.0, 1.0);
        if let Some(element) = self.active() {
            element.set_volume(volume * progress);
        }
        if let Some(element) = self.standby() {
            element.set_volume(volume * (1.0 - progress));
        }
        if progress >= 1.0 {
            self.stop_fade();
        }
    }

    pub fn is_fading(self) -> bool {
        self.fading.get_value()
    }

    /// Ends a fade: the old track stops.
    pub fn stop_fade(self) {
        if self.fading.get_value() {
            self.fading.set_value(false);
            self.stop_standby();
        }
    }

    /// Forgets the next track and empties the standby element (a new
    /// track is chosen).
    pub fn clear(self) {
        self.fading.set_value(false);
        self.next.set_value(None);
        self.stop_standby();
    }

    /// The volume and mute of both elements.
    pub fn set_volume(self, volume: f64, muted: bool) {
        for which in 0..2 {
            if let Some(element) = self.element(which) {
                element.set_volume(volume);
                element.set_muted(muted);
            }
        }
    }

    fn stop_standby(self) {
        if let Some(element) = self.standby() {
            drop(element.pause());
            drop(element.remove_attribute("src"));
            element.load();
        }
    }

    /// Reads the viewer's crossfade length (in the browser).
    pub fn restore_crossfade(self) {
        let stored = local_storage()
            .and_then(|storage| storage.get_item(CROSSFADE_KEY).ok().flatten())
            .and_then(|text| text.parse::<u32>().ok())
            .filter(|seconds| CROSSFADES.contains(seconds));
        if let Some(seconds) = stored {
            self.crossfade.set(seconds);
        }
    }

    /// The next crossfade length (off, 3 s, 6 s), kept.
    pub fn cycle_crossfade(self) {
        let current = self.crossfade.get_untracked();
        let position = CROSSFADES
            .iter()
            .position(|seconds| *seconds == current)
            .unwrap_or(0);
        let next = CROSSFADES[(position + 1) % CROSSFADES.len()];
        self.crossfade.set(next);
        if let Some(storage) = local_storage() {
            drop(storage.set_item(CROSSFADE_KEY, &next.to_string()));
        }
    }
}

fn local_storage() -> Option<Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::playback_info::PlayMethod;
    use crate::playback_info::SourceFacts;

    #[test]
    fn the_preload_is_the_next_track_only_while_its_entry_is() {
        let deck = MusicDeck::new();
        deck.preload(Preloaded {
            index: 2,
            item_id: "b".to_owned(),
            plan: PlaybackPlan {
                url: String::new(),
                play_method: PlayMethod::DirectPlay,
                is_hls: false,
                media_source_id: String::new(),
                play_session_id: String::new(),
                audio_stream_index: None,
                subtitle_stream_index: None,
                streams: Vec::new(),
                fonts: Vec::new(),
                source: SourceFacts::default(),
            },
        });
        assert!(deck.has_next_at(2, "b"));
        assert!(
            !deck.has_next_at(2, "x"),
            "another track queued next at the same place"
        );
        assert!(!deck.has_next_at(3, "b"), "moved down the queue");
    }
}
