//! `MusicGain`: audio normalization in the music player, as jellyfin-web's
//! `htmlAudioPlayer` does it: each track's `NormalizationGain` (decibels
//! to bring it to the server's target loudness), or its album's, applied
//! by a Web Audio gain node behind the track's `<audio>` element. The
//! choice (`Normalization`) is jellyfin-web's
//! `{user id}-selectAudioNormalization`, track gain by default.
//!
//! Behind the gain nodes is the device's equalizer profile, if any
//! (`EqualizerChain`, P23.8p). The graph is built only once the context
//! runs, and until then tracks play unnormalized and unequalized. The
//! element's volume still applies (before the graph), so volume and
//! crossfade are unchanged.

use leptos::prelude::*;
use web_sys::GainNode;
use web_sys::HtmlMediaElement;

use crate::equalizer_chain;
use crate::equalizer_chain::EqualizerChain;
use crate::equalizer_chain::Profile;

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

/// Each deck element's gain node, once routed, and the equalizer behind
/// them; `Copy` handles.
#[derive(Debug, Clone, Copy)]
pub struct MusicGain {
    nodes: StoredValue<[Option<GainNode>; 2], LocalStorage>,
    /// Each element's last factor (kept for routing it later).
    factors: StoredValue<[f64; 2]>,
    equalizer: EqualizerChain,
}

impl Default for MusicGain {
    fn default() -> Self {
        Self::new()
    }
}

impl MusicGain {
    pub fn new() -> Self {
        Self {
            nodes: StoredValue::new_local([None, None]),
            factors: StoredValue::new([1.0, 1.0]),
            equalizer: EqualizerChain::new(),
        }
    }

    /// Sets the gain behind `element` (deck slot `which`) to `factor`,
    /// routing it first when the audio context runs; a factor of 1 on an
    /// element not routed, with no equalizer profile, changes nothing.
    pub async fn apply(self, which: usize, element: &HtmlMediaElement, factor: f64) {
        self.factors.update_value(|factors| {
            if let Some(slot) = factors.get_mut(which) {
                *slot = factor;
            }
        });
        let routed = self
            .nodes
            .with_value(|nodes| nodes.get(which).cloned().flatten());
        let plain = (factor - 1.0).abs() < f64::EPSILON && !self.equalizer.is_active();
        let node = match routed {
            Some(node) => node,
            None if plain || !equalizer_chain::plays_from_here(element) => return,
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

    /// Makes `profile` the equalizer's (`None`: none), then routes
    /// `elements` (each slot's, if any) not routed yet, which it needs.
    pub async fn set_equalizer(
        self,
        profile: Option<Profile>,
        elements: [Option<HtmlMediaElement>; 2],
    ) {
        self.equalizer.set(profile);
        for (which, element) in elements.iter().enumerate() {
            if let Some(element) = element {
                let factor = self
                    .factors
                    .with_value(|factors| factors.get(which).copied().unwrap_or(1.0));
                self.apply(which, element, factor).await;
            }
        }
    }

    /// `element` routed through a gain node of the running context, then
    /// the equalizer.
    async fn route(self, element: &HtmlMediaElement) -> Option<GainNode> {
        let context = self.equalizer.running_context().await?;
        let source = context.create_media_element_source(element).ok()?;
        let node = context.create_gain().ok()?;
        source.connect_with_audio_node(&node).ok()?;
        let input = self.equalizer.input(&context)?;
        node.connect_with_audio_node(&input).ok()?;
        Some(node)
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
