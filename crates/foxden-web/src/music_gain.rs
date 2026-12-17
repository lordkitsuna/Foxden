//! `MusicGain`: audio normalization in the music player, as jellyfin-web's
//! `htmlAudioPlayer` does it: each track's `NormalizationGain` (decibels
//! to bring it to the server's target loudness), or its album's, applied
//! by a Web Audio gain node behind the track's `<audio>` element. The
//! choice (`Normalization`) is jellyfin-web's
//! `{user id}-selectAudioNormalization`, track gain by default.
//!
//! An element routed through an audio context is heard only while the
//! context runs, and a browser keeps a context suspended until the page
//! has been interacted with: the graph is built only once the context
//! runs, and until then tracks play unnormalized. The element's volume
//! still applies (before the graph), so volume and crossfade are
//! unchanged.

use leptos::prelude::*;
use web_sys::AudioContext;
use web_sys::AudioContextState;
use web_sys::GainNode;
use web_sys::HtmlMediaElement;

/// The key, after the user's id and a dash.
pub const NORMALIZATION_KEY: &str = "selectAudioNormalization";

/// jellyfin-web's normalization choices.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Normalization {
    /// Each track at the target loudness (the album's gain without one).
    #[default]
    TrackGain,
    /// Every track of an album by the album's gain (the track's without
    /// one), keeping the album's own dynamics.
    AlbumGain,
    Off,
}

impl Normalization {
    pub const ALL: [Self; 3] = [Self::TrackGain, Self::AlbumGain, Self::Off];

    /// The stored value (jellyfin-web's).
    pub fn as_stored(self) -> &'static str {
        match self {
            Self::TrackGain => "TrackGain",
            Self::AlbumGain => "AlbumGain",
            Self::Off => "Off",
        }
    }

    #[cfg(feature = "ssr")]
    pub fn label_key(self) -> &'static str {
        match self {
            Self::TrackGain => "LabelTrackGain",
            Self::AlbumGain => "LabelAlbumGain",
            Self::Off => "Off",
        }
    }

    /// The choice stored as `stored` (track gain when unset or unknown,
    /// as jellyfin-web reads it).
    pub fn from_stored(stored: Option<&str>) -> Self {
        Self::ALL
            .into_iter()
            .find(|choice| Some(choice.as_stored()) == stored)
            .unwrap_or_default()
    }

    /// The gain factor for a track with `track` and `album` gains (in
    /// decibels); 1 without either, or with normalization off.
    pub fn factor(self, track: Option<f32>, album: Option<f32>) -> f64 {
        let decibels = match self {
            Self::TrackGain => track.or(album),
            Self::AlbumGain => album.or(track),
            Self::Off => None,
        };
        decibels.map_or(1.0, |decibels| 10_f64.powf(f64::from(decibels) / 20.0))
    }
}

/// The audio context and each deck element's gain node, once routed;
/// `Copy` handles.
#[derive(Debug, Clone, Copy)]
pub struct MusicGain {
    context: StoredValue<Option<AudioContext>, LocalStorage>,
    nodes: StoredValue<[Option<GainNode>; 2], LocalStorage>,
}

impl Default for MusicGain {
    fn default() -> Self {
        Self::new()
    }
}

impl MusicGain {
    pub fn new() -> Self {
        Self {
            context: StoredValue::new_local(None),
            nodes: StoredValue::new_local([None, None]),
        }
    }

    /// Sets the gain behind `element` (deck slot `which`) to `factor`,
    /// routing it first when the audio context runs; a factor of 1 on an
    /// element not routed changes nothing.
    pub async fn apply(self, which: usize, element: &HtmlMediaElement, factor: f64) {
        let routed = self
            .nodes
            .with_value(|nodes| nodes.get(which).cloned().flatten());
        let node = match routed {
            Some(node) => node,
            None if (factor - 1.0).abs() < f64::EPSILON => return,
            None => {
                let Some(node) = self.route(element).await else {
                    return;
                };
                self.nodes.update_value(|nodes| {
                    if let Some(slot) = nodes.get_mut(which) {
                        *slot = Some(node.clone());
                    }
                });
                node
            }
        };
        #[expect(
            clippy::cast_possible_truncation,
            reason = "Web Audio takes single precision; a gain factor fits"
        )]
        node.gain().set_value(factor as f32);
    }

    /// `element` routed through a gain node of the running context.
    async fn route(self, element: &HtmlMediaElement) -> Option<GainNode> {
        let context = self.running_context().await?;
        let source = context.create_media_element_source(element).ok()?;
        let node = context.create_gain().ok()?;
        source.connect_with_audio_node(&node).ok()?;
        node.connect_with_audio_node(&context.destination()).ok()?;
        Some(node)
    }

    /// The audio context, made once, if it runs (or can be resumed).
    async fn running_context(self) -> Option<AudioContext> {
        use wasm_bindgen_futures::JsFuture;

        let context = match self.context.with_value(Clone::clone) {
            Some(context) => context,
            None => {
                let context = AudioContext::new().ok()?;
                self.context.set_value(Some(context.clone()));
                context
            }
        };
        if context.state() != AudioContextState::Running
            && let Ok(resumed) = context.resume()
        {
            drop(JsFuture::from(resumed).await);
        }
        (context.state() == AudioContextState::Running).then_some(context)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_pick_their_gain_and_fall_back_to_the_other() {
        let close = |left: f64, right: f64| (left - right).abs() < 1e-9;
        assert!(close(
            Normalization::TrackGain.factor(Some(-6.0), Some(-3.0)),
            10_f64.powf(-0.3)
        ));
        assert!(close(
            Normalization::TrackGain.factor(None, Some(-20.0)),
            0.1
        ));
        assert!(close(
            Normalization::AlbumGain.factor(Some(-6.0), Some(-20.0)),
            0.1
        ));
        assert!(close(
            Normalization::AlbumGain.factor(Some(-20.0), None),
            0.1
        ));
        assert!(close(
            Normalization::Off.factor(Some(-6.0), Some(-3.0)),
            1.0
        ));
        assert!(close(Normalization::TrackGain.factor(None, None), 1.0));
        assert_eq!(Normalization::from_stored(None), Normalization::TrackGain);
        assert_eq!(
            Normalization::from_stored(Some("AlbumGain")),
            Normalization::AlbumGain
        );
        assert_eq!(
            Normalization::from_stored(Some("odd")),
            Normalization::TrackGain
        );
    }
}
