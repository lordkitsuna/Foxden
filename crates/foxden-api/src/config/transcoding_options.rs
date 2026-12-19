//! `TranscodingOptions`: our transcoding settings (docs/architecture.md section 1), kept in
//! `transcoding.toml`; Jellyfin has no counterpart.

use std::time::Duration;

use foxden_media::adaptive_presets::AdaptivePresets;
use foxden_media::backend_chain::FallbackPolicy;
use foxden_media::playback_steps::PlaybackSteps;
use serde::Deserialize;
use serde::Serialize;

/// `AdaptivePresetMargin` by default.
const DEFAULT_MARGIN: f32 = 2.0;
/// `SegmentParallelChunkSeconds` by default.
const DEFAULT_CHUNK_SECONDS: u32 = 60;
/// `SegmentParallelCoresPerWorker` and `SegmentParallelMaxWorkers` by
/// default: conservative, since every playback gets its own group.
const DEFAULT_CORES_PER_WORKER: u32 = 8;
const DEFAULT_MAX_WORKERS: u32 = 4;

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
    /// (ADR 0024): 0 (the default) from the physical cores, one per
    /// `SegmentParallelCoresPerWorker` up to `SegmentParallelMaxWorkers`
    /// and shared with the encodes already running; 1 turns it off; more
    /// sets the count for every playback.
    pub segment_parallel_workers: u32,
    /// Physical cores per automatic worker (default 8, at least 1). A
    /// server with one or two viewers can go lower (towards 1) for faster,
    /// higher quality encodes; a busy one should keep it high, since each
    /// playback takes its share.
    pub segment_parallel_cores_per_worker: u32,
    /// The most automatic workers per playback (default 4, at least 1).
    pub segment_parallel_max_workers: u32,
    /// Seconds of segments per worker chunk (default 60, at least one
    /// segment).
    pub segment_parallel_chunk_seconds: u32,
    /// Turns on Vulkan Video in Mesa's Intel driver (ANV), which keeps it
    /// behind `ANV_DEBUG=video-decode,video-encode` because Mesa does not
    /// count it as finished yet (docs/pitfalls.md); off by default. Read
    /// at start-up: a change takes a restart.
    pub intel_vulkan_video: bool,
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
            segment_parallel_cores_per_worker: DEFAULT_CORES_PER_WORKER,
            segment_parallel_max_workers: DEFAULT_MAX_WORKERS,
            segment_parallel_chunk_seconds: DEFAULT_CHUNK_SECONDS,
            intel_vulkan_video: false,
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

    /// Workers for a playback on `physical_cores` with `others` encodes
    /// running (1: one ffmpeg).
    #[must_use]
    pub fn segment_workers(&self, physical_cores: usize, others: usize) -> usize {
        let count = |value: u32| usize::try_from(value).unwrap_or(usize::MAX).max(1);
        match self.segment_parallel_workers {
            0 => {
                let per_worker = count(self.segment_parallel_cores_per_worker);
                let most = count(self.segment_parallel_max_workers);
                let host = (physical_cores / per_worker).clamp(1, most);
                (host / (others + 1)).max(1)
            }
            workers => count(workers),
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
    use foxden_media::backend_chain::FallbackPolicy;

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
        let personal = TranscodingOptions {
            segment_parallel_cores_per_worker: 2,
            segment_parallel_max_workers: 8,
            ..TranscodingOptions::default()
        };
        assert_eq!(
            personal.segment_workers(16, 0),
            8,
            "a server for one viewer"
        );
        assert_eq!(
            personal.segment_workers(16, 1),
            4,
            "halved for a second encode"
        );
        assert_eq!(personal.segment_workers(64, 0), 8, "the cap holds");
        let zeros = TranscodingOptions {
            segment_parallel_cores_per_worker: 0,
            segment_parallel_max_workers: 0,
            ..TranscodingOptions::default()
        };
        assert_eq!(zeros.segment_workers(16, 0), 1, "0 counts as 1 for both");
    }
}
