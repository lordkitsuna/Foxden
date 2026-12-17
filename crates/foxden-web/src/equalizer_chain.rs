//! `EqualizerChain`: the active equalizer profile (P23.8p) in a player's
//! Web Audio graph: a preamp gain node, then one `IIRFilterNode` per band
//! with the RBJ audio EQ cookbook's coefficients at the context's rate
//! (the built-in `BiquadFilterNode` shelves ignore Q, which AutoEQ's
//! shelves need), then the speakers. Sources connect to its input; with
//! no profile the input goes straight to the speakers.
//!
//! The profile is each device's choice: its id is kept in local storage
//! (`{user id}-foxden-equalizer`), the profiles on the server
//! (`/foxden/Users/{userId}/EqualizerProfiles`). The settings page
//! announces a change (`foxden-local-setting`), and players load it again.

use std::f64::consts::PI;

use leptos::prelude::*;
use serde::Deserialize;
use web_sys::AudioContext;
use web_sys::AudioNode;
use web_sys::GainNode;

use crate::browser_api::BrowserApi;
use crate::browser_settings;

/// The key, after the user's id and a dash: the active profile's id, ""
/// or absent for none.
pub const ACTIVE_KEY: &str = "foxden-equalizer";

/// The event local settings send when one changes (`detail`: the key).
pub const CHANGE_EVENT: &str = "foxden-local-setting";

/// A band's kind, as the server names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum BandType {
    Peak,
    LowShelf,
    HighShelf,
    LowPass,
    HighPass,
}

/// One band, as the server sends it.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Band {
    pub r#type: BandType,
    pub frequency: f64,
    #[serde(default)]
    pub gain: f64,
    pub q: f64,
}

/// A profile, as the server sends it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Profile {
    pub id: String,
    #[serde(default)]
    pub preamp: f64,
    #[serde(default)]
    pub filters: Vec<Band>,
}

/// A biquad's coefficients, normalized so that `feedback[0]` is 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Biquad {
    pub feedforward: [f64; 3],
    pub feedback: [f64; 3],
}

impl Biquad {
    /// `band`'s filter at `sample_rate` (the RBJ cookbook's formulas, Q
    /// for the shelves too); `None` when it cannot be built there (a
    /// frequency at or above the Nyquist frequency, a Q of 0).
    pub fn for_band(band: &Band, sample_rate: f64) -> Option<Self> {
        if !(band.frequency > 0.0 && band.frequency < sample_rate / 2.0 && band.q > 0.0) {
            return None;
        }
        let amplitude = 10_f64.powf(band.gain / 40.0);
        let omega = 2.0 * PI * band.frequency / sample_rate;
        let (sin, cos) = omega.sin_cos();
        let alpha = sin / (2.0 * band.q);
        let root = 2.0 * amplitude.sqrt() * alpha;
        let (b, a) = match band.r#type {
            BandType::Peak => (
                [1.0 + alpha * amplitude, -2.0 * cos, 1.0 - alpha * amplitude],
                [1.0 + alpha / amplitude, -2.0 * cos, 1.0 - alpha / amplitude],
            ),
            BandType::LowShelf => {
                let (plus, minus) = (amplitude + 1.0, amplitude - 1.0);
                (
                    [
                        amplitude * (plus - minus * cos + root),
                        2.0 * amplitude * (minus - plus * cos),
                        amplitude * (plus - minus * cos - root),
                    ],
                    [
                        plus + minus * cos + root,
                        -2.0 * (minus + plus * cos),
                        plus + minus * cos - root,
                    ],
                )
            }
            BandType::HighShelf => {
                let (plus, minus) = (amplitude + 1.0, amplitude - 1.0);
                (
                    [
                        amplitude * (plus + minus * cos + root),
                        -2.0 * amplitude * (minus + plus * cos),
                        amplitude * (plus + minus * cos - root),
                    ],
                    [
                        plus - minus * cos + root,
                        2.0 * (minus - plus * cos),
                        plus - minus * cos - root,
                    ],
                )
            }
            BandType::LowPass => (
                [(1.0 - cos) / 2.0, 1.0 - cos, (1.0 - cos) / 2.0],
                [1.0 + alpha, -2.0 * cos, 1.0 - alpha],
            ),
            BandType::HighPass => (
                [(1.0 + cos) / 2.0, -(1.0 + cos), (1.0 + cos) / 2.0],
                [1.0 + alpha, -2.0 * cos, 1.0 - alpha],
            ),
        };
        let first = a[0];
        Some(Self {
            feedforward: b.map(|value| value / first),
            feedback: a.map(|value| value / first),
        })
    }

    /// The gain at `frequency`, in decibels (the settings page's curve).
    #[cfg(any(test, feature = "ssr"))]
    pub fn response_decibels(&self, frequency: f64, sample_rate: f64) -> f64 {
        let omega = 2.0 * PI * frequency / sample_rate;
        // H(z) at z = e^(jω): (b0 + b1 z^-1 + b2 z^-2) / (a0 + ...).
        let at = |coefficients: [f64; 3]| {
            let mut real = 0.0;
            let mut imaginary = 0.0;
            for (power, coefficient) in coefficients.iter().enumerate() {
                #[expect(clippy::cast_precision_loss, reason = "0 to 2")]
                let angle = -omega * power as f64;
                real += coefficient * angle.cos();
                imaginary += coefficient * angle.sin();
            }
            real.hypot(imaginary)
        };
        20.0 * (at(self.feedforward) / at(self.feedback)).log10()
    }
}

/// A player's audio context and the chain's nodes in it; `Copy` handles.
///
/// An element routed through an audio context is heard only while the
/// context runs, and a browser keeps a context suspended until the page
/// has been interacted with: players route an element only once the
/// context runs (`running_context`), and until then it plays as it is.
#[derive(Debug, Clone, Copy)]
pub struct EqualizerChain {
    context: StoredValue<Option<AudioContext>, LocalStorage>,
    /// The preamp, which sources connect to.
    input: StoredValue<Option<GainNode>, LocalStorage>,
    /// The bands after it.
    filters: StoredValue<Vec<AudioNode>, LocalStorage>,
    /// The profile wanted, set before or after the graph exists.
    profile: StoredValue<Option<Profile>, LocalStorage>,
}

impl Default for EqualizerChain {
    fn default() -> Self {
        Self::new()
    }
}

impl EqualizerChain {
    pub fn new() -> Self {
        Self {
            context: StoredValue::new_local(None),
            input: StoredValue::new_local(None),
            filters: StoredValue::new_local(Vec::new()),
            profile: StoredValue::new_local(None),
        }
    }

    /// Whether a profile is active (sources need routing through it).
    pub fn is_active(self) -> bool {
        self.profile.with_value(Option::is_some)
    }

    /// The audio context, made once, if it runs (or can be resumed).
    pub async fn running_context(self) -> Option<AudioContext> {
        use wasm_bindgen_futures::JsFuture;
        use web_sys::AudioContextState;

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

    /// The node sources connect to in `context`, made once.
    pub fn input(self, context: &AudioContext) -> Option<GainNode> {
        if let Some(input) = self.input.with_value(Clone::clone) {
            return Some(input);
        }
        let input = context.create_gain().ok()?;
        self.input.set_value(Some(input.clone()));
        self.rebuild();
        Some(input)
    }

    /// Makes `profile` the active one (`None`: none), at once when the
    /// graph exists.
    pub fn set(self, profile: Option<Profile>) {
        self.profile.set_value(profile);
        self.rebuild();
    }

    /// The input through the profile's bands to the speakers.
    fn rebuild(self) {
        use web_sys::js_sys::Float64Array;

        let (Some(context), Some(input)) = (
            self.context.with_value(Clone::clone),
            self.input.with_value(Clone::clone),
        ) else {
            return;
        };
        drop(input.disconnect());
        for filter in self.filters.with_value(Clone::clone) {
            drop(filter.disconnect());
        }
        let profile = self.profile.with_value(Clone::clone);
        let preamp = profile.as_ref().map_or(0.0, |profile| profile.preamp);
        #[expect(
            clippy::cast_possible_truncation,
            reason = "Web Audio takes single precision; a gain factor fits"
        )]
        input.gain().set_value(10_f64.powf(preamp / 20.0) as f32);
        let rate = f64::from(context.sample_rate());
        let mut built: Vec<AudioNode> = Vec::new();
        let mut last: AudioNode = input.into();
        for band in profile.iter().flat_map(|profile| profile.filters.iter()) {
            let Some(biquad) = Biquad::for_band(band, rate) else {
                continue;
            };
            let feedforward = Float64Array::from(&biquad.feedforward[..]);
            let feedback = Float64Array::from(&biquad.feedback[..]);
            let Ok(node) = context.create_iir_filter(&feedforward, &feedback) else {
                continue;
            };
            let node: AudioNode = node.into();
            if last.connect_with_audio_node(&node).is_ok() {
                last = node.clone();
                built.push(node);
            }
        }
        drop(last.connect_with_audio_node(&context.destination()));
        self.filters.set_value(built);
    }
}

/// The active profile of `user_id` on this device, from the server;
/// `None` when none is chosen, it is gone or the server has none.
pub async fn load_active(api: &BrowserApi, user_id: &str) -> Option<Profile> {
    let id = browser_settings::stored_for_user(user_id, ACTIVE_KEY).filter(|id| !id.is_empty())?;
    let path = format!("foxden/Users/{user_id}/EqualizerProfiles");
    let profiles: Vec<Profile> = api.get_json(&path).await.ok()?;
    profiles
        .into_iter()
        .find(|profile| same_id(&profile.id, &id))
}

/// Whether `event` (a `CHANGE_EVENT`) says `user_id`'s active profile on
/// this device changed (on the settings page).
pub fn is_change(event: &web_sys::Event, user_id: &str) -> bool {
    use web_sys::wasm_bindgen::JsCast;

    let key = format!("{user_id}-{ACTIVE_KEY}");
    event
        .dyn_ref::<web_sys::CustomEvent>()
        .and_then(|event| event.detail().as_string())
        .is_some_and(|detail| detail == key)
}

/// Whether `element` plays from this site: an element from elsewhere
/// without CORS would be silent through Web Audio, so it is not routed.
pub fn plays_from_here(element: &web_sys::HtmlMediaElement) -> bool {
    let source = element.current_src();
    let origin = web_sys::window().and_then(|window| window.location().origin().ok());
    source.is_empty() || origin.is_some_and(|origin| source.starts_with(&format!("{origin}/")))
}

/// Whether two ids name the same profile (with or without dashes).
fn same_id(left: &str, right: &str) -> bool {
    let plain = |id: &str| id.replace('-', "").to_ascii_lowercase();
    plain(left) == plain(right)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f64 = 48_000.0;

    fn band(r#type: BandType, frequency: f64, gain: f64, q: f64) -> Band {
        Band {
            r#type,
            frequency,
            gain,
            q,
        }
    }

    fn close(left: f64, right: f64) -> bool {
        (left - right).abs() < 0.05
    }

    #[test]
    fn peaks_have_their_gain_at_their_frequency() {
        let peak = Biquad::for_band(&band(BandType::Peak, 1000.0, -6.0, 1.4), RATE).expect("built");
        assert!(close(peak.response_decibels(1000.0, RATE), -6.0));
        assert!(
            peak.response_decibels(20.0, RATE).abs() < 0.1,
            "flat far away"
        );
        assert!(close(peak.feedback[0], 1.0), "normalized");
    }

    #[test]
    fn shelves_and_passes_shape_their_ends() {
        let low = Biquad::for_band(&band(BandType::LowShelf, 105.0, 5.5, 0.7), RATE).expect("low");
        assert!(close(low.response_decibels(10.0, RATE), 5.5), "full below");
        assert!(
            close(low.response_decibels(105.0, RATE), 2.75),
            "half at the corner"
        );
        assert!(low.response_decibels(10_000.0, RATE).abs() < 0.1);
        let high =
            Biquad::for_band(&band(BandType::HighShelf, 8000.0, -4.0, 0.7), RATE).expect("high");
        assert!(close(high.response_decibels(8000.0, RATE), -2.0));
        assert!(high.response_decibels(50.0, RATE).abs() < 0.1);
        let pass =
            Biquad::for_band(&band(BandType::HighPass, 40.0, 0.0, 0.707), RATE).expect("pass");
        assert!(
            close(pass.response_decibels(40.0, RATE), -3.0),
            "Butterworth corner"
        );
        assert!(pass.response_decibels(5000.0, RATE).abs() < 0.1);
        let low_pass = Biquad::for_band(&band(BandType::LowPass, 18_000.0, 0.0, 0.707), RATE)
            .expect("low pass");
        assert!(low_pass.response_decibels(100.0, RATE).abs() < 0.1);
    }

    #[test]
    fn bands_past_the_nyquist_frequency_are_left_out() {
        assert!(Biquad::for_band(&band(BandType::Peak, 22_000.0, 3.0, 1.0), 44_100.0).is_some());
        assert!(Biquad::for_band(&band(BandType::Peak, 22_050.0, 3.0, 1.0), 44_100.0).is_none());
        assert!(Biquad::for_band(&band(BandType::Peak, 1000.0, 3.0, 0.0), RATE).is_none());
    }

    #[test]
    fn profiles_read_from_the_server() {
        let json = r#"{"Id":"0f1e","Name":"Buds","Preamp":-6.2,
            "Filters":[{"Type":"LowShelf","Frequency":105.0,"Gain":5.5,"Q":0.7}]}"#;
        let profile: Profile = serde_json::from_str(json).expect("read");
        assert_eq!(profile.filters[0].r#type, BandType::LowShelf);
        assert!(same_id("0F-1E", "0f1e"));
    }
}
