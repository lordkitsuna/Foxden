//! `TranscodingOptions`: our transcoding settings (PLAN section 1), kept in
//! `transcoding.toml`; Jellyfin has no counterpart.

use jf_media::adaptive_presets::AdaptivePresets;
use jf_media::backend_chain::FallbackPolicy;
use serde::Deserialize;
use serde::Serialize;

/// `AdaptivePresetMargin` by default.
const DEFAULT_MARGIN: f32 = 2.0;
/// Below this a preset could fall behind with the first scene change.
const MINIMUM_MARGIN: f32 = 1.2;

/// The transcoding settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct TranscodingOptions {
    /// `Ffmpeg` (default): jobs no native backend takes run in
    /// jellyfin-ffmpeg; `Fail`: they are refused.
    pub fallback_policy: String,
    /// Software x264/x265 encodes start at the slowest preset this host
    /// has kept `AdaptivePresetMargin` times real time with under similar
    /// load (ADR 0025); off by default. An `EncoderPreset` set in the
    /// encoding options wins.
    pub adaptive_encoder_preset: bool,
    /// Times real time a preset must keep (at least 1.2; default 2).
    pub adaptive_preset_margin: f32,
}

impl Default for TranscodingOptions {
    fn default() -> Self {
        Self {
            fallback_policy: FallbackPolicy::Ffmpeg.as_str().to_owned(),
            adaptive_encoder_preset: false,
            adaptive_preset_margin: DEFAULT_MARGIN,
        }
    }
}

impl TranscodingOptions {
    /// The adaptive preset rule, when it is on.
    #[must_use]
    pub fn adaptive_presets(&self) -> Option<AdaptivePresets> {
        let margin = if self.adaptive_preset_margin.is_finite() {
            self.adaptive_preset_margin.max(MINIMUM_MARGIN)
        } else {
            DEFAULT_MARGIN
        };
        self.adaptive_encoder_preset
            .then_some(AdaptivePresets { margin })
    }

    /// The policy; an unknown value counts as `Ffmpeg`, so no typo turns
    /// the fallback off.
    #[must_use]
    pub fn fallback_policy(&self) -> FallbackPolicy {
        self.fallback_policy.parse().unwrap_or_else(|_| {
            tracing::warn!(value = %self.fallback_policy, "unknown FallbackPolicy, using Ffmpeg");
            FallbackPolicy::Ffmpeg
        })
    }
}

#[cfg(test)]
mod tests {
    use jf_media::backend_chain::FallbackPolicy;

    use super::TranscodingOptions;

    #[test]
    fn policies_and_typos() {
        assert_eq!(
            TranscodingOptions::default().fallback_policy(),
            FallbackPolicy::Ffmpeg
        );
        let fail = TranscodingOptions {
            fallback_policy: "Fail".to_owned(),
            ..TranscodingOptions::default()
        };
        assert_eq!(fail.fallback_policy(), FallbackPolicy::Fail);
        let typo = TranscodingOptions {
            fallback_policy: "Fial".to_owned(),
            ..TranscodingOptions::default()
        };
        assert_eq!(
            typo.fallback_policy(),
            FallbackPolicy::Ffmpeg,
            "never off by accident"
        );
    }

    #[test]
    fn adaptive_presets() {
        assert_eq!(
            TranscodingOptions::default().adaptive_presets(),
            None,
            "off by default"
        );
        let low = TranscodingOptions {
            adaptive_encoder_preset: true,
            adaptive_preset_margin: 0.5,
            ..TranscodingOptions::default()
        };
        let rule = low.adaptive_presets().expect("on");
        assert!(
            (rule.margin - 1.2).abs() < f32::EPSILON,
            "a margin below 1.2 is raised"
        );
    }
}
