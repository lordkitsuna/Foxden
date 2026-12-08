//! `Subtitles`: the player's subtitle layer and its settings. The text
//! size is the viewer's own and kept in the browser (jellyfin-web keeps
//! its subtitle appearance per browser too); the offset lasts for the
//! playback.

use leptos::html::Div;
use leptos::prelude::*;
use web_sys::HtmlMediaElement;
use web_sys::Storage;

use crate::playback_info::StreamAnswer;
use crate::subtitle_track::SubtitleTrack;

/// Where the text size is kept in the browser.
const SIZE_KEY: &str = "jf-subtitle-size";

/// The step of the offset buttons, in seconds.
pub const OFFSET_STEP: f64 = 0.5;

/// The text size (jellyfin-web's `textSize`, fewer steps).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubtitleSize {
    Small,
    Normal,
    Large,
    Larger,
}

impl SubtitleSize {
    pub const ALL: [Self; 4] = [Self::Small, Self::Normal, Self::Large, Self::Larger];

    /// The factor on the layer's base size.
    pub fn scale(self) -> f64 {
        match self {
            Self::Small => 0.8,
            Self::Normal => 1.0,
            Self::Large => 1.25,
            Self::Larger => 1.5,
        }
    }

    fn as_key(self) -> &'static str {
        match self {
            Self::Small => "small",
            Self::Normal => "normal",
            Self::Large => "large",
            Self::Larger => "larger",
        }
    }

    fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|size| size.as_key() == key)
    }
}

/// The subtitle layer's handles; all `Copy`.
#[derive(Debug, Clone, Copy)]
pub struct Subtitles {
    pub layer: NodeRef<Div>,
    pub size: RwSignal<SubtitleSize>,
    /// The seconds the cues are shifted by (later when positive).
    pub offset: RwSignal<f64>,
    track: StoredValue<Option<SubtitleTrack>, LocalStorage>,
}

impl Default for Subtitles {
    fn default() -> Self {
        Self::new()
    }
}

impl Subtitles {
    pub fn new() -> Self {
        Self {
            layer: NodeRef::new(),
            size: RwSignal::new(SubtitleSize::Normal),
            offset: RwSignal::new(0.0),
            track: StoredValue::new_local(None),
        }
    }

    /// Reads the viewer's text size (in the browser, after hydration).
    pub fn restore_size(self) {
        let stored = local_storage().and_then(|storage| storage.get_item(SIZE_KEY).ok().flatten());
        if let Some(size) = stored.as_deref().and_then(SubtitleSize::from_key) {
            self.size.set(size);
        }
    }

    /// Shows `stream` (delivered apart) instead of the current track, or
    /// nothing; resolves once it has loaded or after a few seconds, so
    /// that playback can wait for it (ADR 0021).
    pub async fn show(self, video: &HtmlMediaElement, stream: Option<&StreamAnswer>) {
        self.hide();
        let Some(layer) = self.layer.get_untracked() else {
            return;
        };
        let offset = self.offset.get_untracked();
        let Some(track) =
            stream.and_then(|stream| SubtitleTrack::attach(video, layer.into(), stream, offset))
        else {
            return;
        };
        let loaded = track.loaded();
        self.track.set_value(Some(track));
        loaded.await;
        self.track.update_value(|track| {
            if let Some(track) = track {
                track.apply_pending_offset();
            }
        });
    }

    /// Removes the current track.
    pub fn hide(self) {
        let old = self.track.try_update_value(Option::take).flatten();
        if let Some(track) = old {
            track.detach();
        }
    }

    /// Shifts the subtitles by `seconds` more.
    pub fn shift(self, seconds: f64) {
        self.offset.update(|offset| *offset += seconds);
        self.track.update_value(|track| {
            if let Some(track) = track {
                track.shift(seconds);
            }
        });
    }

    /// Sets and keeps the text size.
    pub fn set_size(self, size: SubtitleSize) {
        self.size.set(size);
        if let Some(storage) = local_storage() {
            drop(storage.set_item(SIZE_KEY, size.as_key()));
        }
    }
}

/// The browser's local storage, where it has one (it may refuse).
fn local_storage() -> Option<Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_round_trip_through_their_keys() {
        for size in SubtitleSize::ALL {
            assert_eq!(
                SubtitleSize::from_key(size.as_key()),
                Some(size),
                "{size:?}"
            );
        }
        assert_eq!(
            SubtitleSize::from_key("huge"),
            None,
            "unknown keys are ignored"
        );
    }
}
