//! `NativeGroupMedia`: mpv in a desktop app as a SyncPlay group's steps
//! drive it (P21.4), for the video player and the music bar alike. mpv
//! answers nothing synchronously, so its state is the player's, kept
//! from its events in the player's signals.

use leptos::prelude::*;

use crate::group_follow::GroupMedia;
use crate::native_player::NativePlayer;

/// A player's mpv and the signals its events keep.
#[derive(Clone, Copy)]
pub struct NativeGroupMedia {
    /// Seconds, as mpv last reported.
    pub position: RwSignal<f64>,
    pub paused: RwSignal<bool>,
    /// mpv, while it plays.
    pub native: StoredValue<Option<NativePlayer>, LocalStorage>,
}

impl NativeGroupMedia {
    fn with_native(&self, act: impl FnOnce(&NativePlayer)) {
        self.native.with_value(|native| {
            if let Some(native) = native {
                act(native);
            }
        });
    }
}

impl GroupMedia for NativeGroupMedia {
    fn position(&self) -> f64 {
        self.position.get_untracked()
    }

    fn is_paused(&self) -> bool {
        self.paused.get_untracked()
    }

    fn is_seeking(&self) -> bool {
        false
    }

    fn play(&self) {
        self.with_native(NativePlayer::play);
    }

    fn pause(&self) {
        self.with_native(NativePlayer::pause);
    }

    fn seek(&self, seconds: f64) {
        self.position.set(seconds);
        self.with_native(|native| native.seek_to(seconds));
    }

    fn set_rate(&self, rate: f64) {
        self.with_native(|native| native.set_rate(rate));
    }

    fn announces_seeks(&self) -> bool {
        false
    }
}
