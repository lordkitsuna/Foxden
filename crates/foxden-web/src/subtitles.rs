//! `Subtitles`: the player's subtitle layer and its settings. The text
//! size and appearance (`SubtitleStyle`) are the viewer's own and kept
//! in the browser (jellyfin-web keeps its subtitle appearance per browser
//! too); the offset lasts for the playback. WebVTT goes through `SubtitleTrack`, ASS/SSA through our
//! renderer (`ass_overlay`, a chunk loaded when first needed).

use leptos::html::Div;
use leptos::prelude::*;
use web_sys::HtmlMediaElement;
use web_sys::Storage;

use crate::ass_overlay;
use crate::ass_overlay::AssDisplay;
use crate::ass_overlay::AssSetup;
use crate::fallback_fonts::FallbackFonts;
use crate::playback_info::StreamAnswer;
use crate::subtitle_style::SubtitleStyle;
use crate::subtitle_track::SubtitleTrack;

/// Where the text size is kept in the browser.
pub const SIZE_KEY: &str = "foxden-subtitle-size";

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

    /// The label's string key (for the server's pages).
    #[cfg(feature = "ssr")]
    pub fn label_key(self) -> &'static str {
        match self {
            Self::Small => "Small",
            Self::Normal => "Normal",
            Self::Large => "Large",
            Self::Larger => "Larger",
        }
    }

    /// The value kept in local storage.
    pub fn as_key(self) -> &'static str {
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

/// The track shown.
enum ShownTrack {
    Text(SubtitleTrack),
    Ass(Box<dyn AssDisplay>),
}

/// Whether a track could be shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShowOutcome {
    Shown,
    /// The ASS renderer could not start: the player falls back to the
    /// server burning the track in.
    RendererFailed,
}

/// The subtitle layer's handles; all `Copy`.
#[derive(Debug, Clone, Copy)]
pub struct Subtitles {
    pub layer: NodeRef<Div>,
    pub size: RwSignal<SubtitleSize>,
    /// How text subtitles look.
    pub style: RwSignal<SubtitleStyle>,
    /// The seconds the cues are shifted by (later when positive).
    pub offset: RwSignal<f64>,
    track: StoredValue<Option<ShownTrack>, LocalStorage>,
    /// Bumped for every track asked for: a renderer that finishes
    /// starting after another track was asked for is stopped.
    generation: StoredValue<u32>,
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
            style: RwSignal::new(SubtitleStyle::default()),
            offset: RwSignal::new(0.0),
            track: StoredValue::new_local(None),
            generation: StoredValue::new(0),
        }
    }

    /// Reads the viewer's text size and appearance (in the browser,
    /// after hydration).
    pub fn restore_settings(self) {
        let storage = local_storage();
        let stored = |key: &str| {
            storage
                .as_ref()
                .and_then(|storage| storage.get_item(key).ok().flatten())
        };
        if let Some(size) = stored(SIZE_KEY).as_deref().and_then(SubtitleSize::from_key) {
            self.size.set(size);
        }
        self.style.set(SubtitleStyle::from_stored(stored));
    }

    /// The layer's style attribute: the text size and appearance.
    pub fn layer_style(self) -> String {
        format!(
            "--subtitle-scale:{};{}",
            self.size.get().scale(),
            self.style.with(SubtitleStyle::css_variables)
        )
    }

    /// Shows `stream` (delivered apart) instead of the current track, or
    /// nothing; resolves once it has loaded or after a few seconds, so
    /// that playback can wait for it (ADR 0021). An ASS/SSA track is drawn
    /// by our renderer with `fonts` (the video's attachments) and the
    /// server's fallback fonts when it enables them (`fallback`).
    pub async fn show(
        self,
        video: &HtmlMediaElement,
        stream: Option<&StreamAnswer>,
        fonts: &[String],
        fallback: &FallbackFonts,
    ) -> ShowOutcome {
        self.hide();
        let generation = self.generation.get_value().wrapping_add(1);
        self.generation.set_value(generation);
        let offset = self.offset.get_untracked();
        let Some(stream) = stream else {
            return ShowOutcome::Shown;
        };
        if is_ass(stream) {
            let Some(url) = stream.external_url() else {
                return ShowOutcome::Shown;
            };
            let setup = AssSetup {
                video: video.clone(),
                script_url: url,
                fonts: fonts.to_vec(),
                fallback: fallback.clone(),
                offset,
            };
            let started = match ass_overlay::load_renderer(setup).await {
                Ok(starting) => starting.await,
                Err(error) => Err(error),
            };
            return match started {
                Ok(display) if self.generation.try_get_value() == Some(generation) => {
                    self.track.set_value(Some(ShownTrack::Ass(display)));
                    ShowOutcome::Shown
                }
                Ok(display) => {
                    display.stop();
                    ShowOutcome::Shown
                }
                Err(error) => {
                    leptos::logging::warn!("ASS renderer: {}", error.0);
                    ShowOutcome::RendererFailed
                }
            };
        }
        let Some(layer) = self.layer.get_untracked() else {
            return ShowOutcome::Shown;
        };
        let Some(track) = SubtitleTrack::attach(video, layer.into(), stream, offset) else {
            return ShowOutcome::Shown;
        };
        let loaded = track.loaded();
        self.track.set_value(Some(ShownTrack::Text(track)));
        loaded.await;
        let still_loading = self
            .track
            .try_update_value(|track| match track {
                Some(ShownTrack::Text(track)) => {
                    track.apply_pending_offset();
                    track.has_pending_offset().then(|| track.finished_loading())
                }
                Some(ShownTrack::Ass(_)) | None => None,
            })
            .flatten();
        if let Some(finished) = still_loading {
            // Played without waiting longer: the offset is applied once
            // the track has loaded after all.
            leptos::task::spawn_local(async move {
                finished.await;
                if self.generation.try_get_value() == Some(generation) {
                    self.track.update_value(|track| {
                        if let Some(ShownTrack::Text(track)) = track {
                            track.apply_pending_offset();
                        }
                    });
                }
            });
        }
        ShowOutcome::Shown
    }

    /// Removes the current track.
    pub fn hide(self) {
        let old = self.track.try_update_value(Option::take).flatten();
        match old {
            Some(ShownTrack::Text(track)) => track.detach(),
            Some(ShownTrack::Ass(display)) => display.stop(),
            None => {}
        }
    }

    /// Shifts the subtitles by `seconds` more.
    pub fn shift(self, seconds: f64) {
        self.offset.update(|offset| *offset += seconds);
        self.track.update_value(|track| match track {
            Some(ShownTrack::Text(track)) => track.shift(seconds),
            Some(ShownTrack::Ass(display)) => display.shift(seconds),
            None => {}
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

/// Whether `stream` is delivered as ASS/SSA (drawn by our renderer).
fn is_ass(stream: &StreamAnswer) -> bool {
    let Some(url) = stream.delivery_url.as_deref() else {
        return false;
    };
    let path = url
        .split('?')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    path.ends_with(".ass") || path.ends_with(".ssa")
}

/// The browser's local storage, where it has one (it may refuse).
fn local_storage() -> Option<Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ass_is_known_by_its_address() {
        let stream = |url: &str| StreamAnswer {
            delivery_method: Some("External".to_owned()),
            delivery_url: Some(url.to_owned()),
            ..StreamAnswer::default()
        };
        assert!(is_ass(&stream(
            "/Videos/a/b/Subtitles/2/0/Stream.ass?ApiKey=k"
        )));
        assert!(is_ass(&stream("/Videos/a/b/Subtitles/2/0/Stream.SSA")));
        assert!(!is_ass(&stream(
            "/Videos/a/b/Subtitles/3/0/Stream.vtt?x=.ass"
        )));
    }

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
