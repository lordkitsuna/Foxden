//! `TranscodingOptions`: our transcoding settings (PLAN section 1), kept in
//! `transcoding.toml`; Jellyfin has no counterpart.

use std::time::Duration;

use jf_media::adaptive_presets::AdaptivePresets;
use jf_media::backend_chain::FallbackPolicy;
use jf_media::playback_steps::PlaybackSteps;
use serde::Deserialize;
use serde::Serialize;

/// `AdaptivePresetMargin` by default.
const DEFAULT_MARGIN: f32 = 2.0;
/// `SegmentParallelChunkSeconds` by default.
const DEFAULT_CHUNK_SECONDS: u32 = 60;
/// Cores per automatic worker, and the most automatic workers.
const CORES_PER_WORKER: usize = 8;
const MOST_WORKERS: usize = 4;

/// `AdaptivePresetHoldSeconds` by default.
const DEFAULT_HOLD_SECONDS: u32 = 60;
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
    /// load (ADR 0025); on by default. An `EncoderPreset` set in the
    /// encoding options wins.
    pub adaptive_encoder_preset: bool,
    /// Times real time a preset must keep (at least 1.2; default 2).
    pub adaptive_preset_margin: f32,
    /// With `AdaptiveEncoderPreset`, HLS encodes also change their preset
    /// during playback, one step at a segment boundary (ADR 0025); on by
    /// default.
    pub adaptive_preset_during_playback: bool,
    /// Seconds a preset runs before a slower one is tried (default 60, at
    /// least 1); a faster one may follow after a third of it.
    pub adaptive_preset_hold_seconds: u32,
    /// ffmpeg workers encoding one HLS playback's chunks side by side
    /// (ADR 0024): 0 (the default) from the cores, one per 8 up to 4 and
    /// shared with the encodes already running; 1 turns it off.
    pub segment_parallel_workers: u32,
    /// Seconds of segments per worker chunk (default 60, at least one
    /// segment).
    pub segment_parallel_chunk_seconds: u32,
}

impl Default for TranscodingOptions {
    fn default() -> Self {
        Self {
            fallback_policy: FallbackPolicy::Ffmpeg.as_str().to_owned(),
            adaptive_encoder_preset: true,
            adaptive_preset_margin: DEFAULT_MARGIN,
            adaptive_preset_during_playback: true,
            adaptive_preset_hold_seconds: DEFAULT_HOLD_SECONDS,
            segment_parallel_workers: 0,
            segment_parallel_chunk_seconds: DEFAULT_CHUNK_SECONDS,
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

    /// The rule for preset changes during playback, when they are on.
    #[must_use]
    pub fn playback_steps(&self) -> Option<PlaybackSteps> {
        let rule = self.adaptive_presets()?;
        self.adaptive_preset_during_playback.then(|| PlaybackSteps {
            margin: rule.margin,
            hold: Duration::from_secs(u64::from(self.adaptive_preset_hold_seconds.max(1))),
        })
    }

    /// Workers for a playback on `cores` cores with `others` encodes
    /// running (1: one ffmpeg).
    #[must_use]
    pub fn segment_workers(&self, cores: usize, others: usize) -> usize {
        match self.segment_parallel_workers {
            0 => {
                let host = (cores / CORES_PER_WORKER).clamp(1, MOST_WORKERS);
                (host / (others + 1)).max(1)
            }
            workers => usize::try_from(workers).unwrap_or(1),
        }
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
        let defaults = TranscodingOptions::default();
        assert!(defaults.adaptive_presets().is_some(), "on by default");
        assert!(defaults.playback_steps().is_some(), "during playback too");
        let off = TranscodingOptions {
            adaptive_encoder_preset: false,
            ..TranscodingOptions::default()
        };
        assert_eq!(off.adaptive_presets(), None);
        assert_eq!(
            off.playback_steps(),
            None,
            "the first switch turns both off"
        );
        let low = TranscodingOptions {
            adaptive_preset_margin: 0.5,
            adaptive_preset_during_playback: false,
            ..TranscodingOptions::default()
        };
        let rule = low.adaptive_presets().expect("on");
        assert!(
            (rule.margin - 1.2).abs() < f32::EPSILON,
            "a margin below 1.2 is raised"
        );
        assert_eq!(
            low.playback_steps(),
            None,
            "changes during playback switched off"
        );
        let steps = TranscodingOptions {
            adaptive_preset_hold_seconds: 0,
            ..TranscodingOptions::default()
        };
        let rule = steps.playback_steps().expect("on");
        assert_eq!(rule.hold.as_secs(), 1, "at least a second");
    }

    #[test]
    fn segment_workers() {
        let automatic = TranscodingOptions::default();
        assert_eq!(
            automatic.segment_workers(2, 0),
            1,
            "small hosts keep one ffmpeg"
        );
        assert_eq!(automatic.segment_workers(16, 0), 2);
        assert_eq!(automatic.segment_workers(64, 0), 4, "at most 4");
        assert_eq!(
            automatic.segment_workers(32, 1),
            2,
            "shared with a running encode"
        );
        assert_eq!(automatic.segment_workers(32, 7), 1);
        let fixed = TranscodingOptions {
            segment_parallel_workers: 3,
            ..TranscodingOptions::default()
        };
        assert_eq!(fixed.segment_workers(2, 5), 3, "as set");
    }
}
