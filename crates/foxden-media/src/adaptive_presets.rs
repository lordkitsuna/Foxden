//! `AdaptivePresets`: the starting x264/x265 preset of a software encode
//! chosen from this host's learned speeds (ADR 0025). The ladder runs
//! from Jellyfin's default for the request down to medium, since slower
//! presets gain nothing with Jellyfin's x264 options (docs/performance.md);
//! x265's leaves out faster, which is veryfast under Jellyfin's options. The
//! slowest preset known to run at least `margin` times real time is
//! taken, and one step further is tried when the last known one has
//! enough headroom to spare. Only file sources are planned and learned
//! from: a stream may arrive slower than ffmpeg could encode it.

use std::sync::Arc;

use crate::encoder_preset::EncoderPreset;
use crate::encoder_speeds::EncoderSpeeds;
use crate::encoder_speeds::SpeedKey;
use crate::encoder_speeds::SpeedLearning;
use crate::encoding_job::EncodingJob;
use crate::media_source::MediaProtocol;
use crate::video_arguments;

/// Fastest to slowest.
pub(crate) const LADDER: [EncoderPreset; 6] = [
    EncoderPreset::Ultrafast,
    EncoderPreset::Superfast,
    EncoderPreset::Veryfast,
    EncoderPreset::Faster,
    EncoderPreset::Fast,
    EncoderPreset::Medium,
];
/// x265's ladder: with Jellyfin's x265 options (`subme`, `merange`, `me`,
/// `rc-lookahead`, the CU and TU sizes, ...) faster sets nothing veryfast
/// does not, and the output is the same byte for byte, so it is skipped.
const X265_LADDER: [EncoderPreset; 5] = [
    EncoderPreset::Ultrafast,
    EncoderPreset::Superfast,
    EncoderPreset::Veryfast,
    EncoderPreset::Fast,
    EncoderPreset::Medium,
];
/// A preset is tried for the first time when the one before ran this much
/// faster than the margin.
const EXPLORE_HEADROOM: f32 = 1.25;
/// What each segment-parallel worker must keep (ADR 0024): at the start
/// and after a seek the client plays the chunk one worker writes, so that
/// worker must outrun playback, with a quarter to spare for heavier
/// scenes. Once it has, the chunks ahead are done and only the group's
/// total speed matters.
const WORKER_MARGIN: f32 = 1.25;

/// The chosen preset and why.
#[derive(Debug, Clone, PartialEq)]
pub struct PresetChoice {
    pub preset: EncoderPreset,
    pub reason: String,
}

/// A software encode about to start.
#[derive(Debug, Clone, Copy)]
pub struct EncodeStart<'a> {
    pub job: &'a EncodingJob,
    /// Jellyfin's preset for the request.
    pub default: EncoderPreset,
    /// The admin's `EncoderPreset` (`Auto` counts as none).
    pub configured: Option<EncoderPreset>,
    /// Other ffmpeg jobs running.
    pub others: usize,
    /// The segment-parallel workers that will encode it (1: one ffmpeg).
    pub workers: usize,
    /// The preset a change during playback chose (`PlaybackSteps`).
    pub forced: Option<EncoderPreset>,
}

/// How a software encode starts: the preset to set (none: as configured)
/// and where its speed is learned (none: not an x264/x265 encode).
#[derive(Debug, Clone, Default)]
pub struct PresetPlan {
    pub preset: Option<EncoderPreset>,
    pub learning: Option<SpeedLearning>,
}

/// The plan for `start`: with no preset configured, the forced one, else
/// with `rule` (the adaptive setting on) the one `rule` chooses; every x264/x265 encode is
/// learned from.
#[must_use]
pub fn plan(
    rule: Option<AdaptivePresets>,
    speeds: &Arc<EncoderSpeeds>,
    start: EncodeStart<'_>,
) -> PresetPlan {
    let job = start.job;
    let encoder = video_arguments::video_encoder(job.output_video_codec.as_deref());
    let (Some(stream), Some((_, height))) = (&job.video_stream, job.output_size()) else {
        return PresetPlan::default();
    };
    // A stream or live source may arrive slower than ffmpeg could encode.
    let from_file = job.media_source.protocol == MediaProtocol::File;
    if !from_file || !job.is_video_request || !matches!(encoder.as_str(), "libx264" | "libx265") {
        return PresetPlan::default();
    }
    let configured = start
        .configured
        .filter(|preset| *preset != EncoderPreset::Auto);
    let key = SpeedKey {
        height_class: SpeedKey::height_class(height),
        source_codec: stream.codec.clone().unwrap_or_default().to_lowercase(),
        encoder,
        preset: configured.unwrap_or(start.default),
        others: SpeedKey::others(start.others),
        workers: SpeedKey::workers(start.workers),
    };
    let preset = match (configured, rule) {
        (Some(preset), _) => {
            tracing::debug!(
                preset = preset.x26x_name(),
                "encoder preset set by the admin"
            );
            None
        }
        (None, _) if start.forced.is_some() => start.forced,
        (None, Some(rule)) => {
            let rule = rule.for_workers(start.workers);
            let choice = rule.choose(speeds, &key, start.default);
            tracing::info!(
                preset = choice.preset.x26x_name(),
                height = key.height_class,
                source = %key.source_codec,
                encoder = %key.encoder,
                others = key.others,
                workers = key.workers,
                reason = %choice.reason,
                "adaptive encoder preset"
            );
            Some(choice.preset)
        }
        (None, None) => None,
    };
    let learning = SpeedLearning {
        store: Arc::clone(speeds),
        key: key.with_preset(preset.or(configured).unwrap_or(start.default)),
    };
    PresetPlan {
        preset,
        learning: Some(learning),
    }
}

/// The presets `encoder` steps through, fastest to slowest.
fn ladder(encoder: &str) -> &'static [EncoderPreset] {
    if encoder == "libx265" {
        &X265_LADDER
    } else {
        &LADDER
    }
}

/// The rule.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AdaptivePresets {
    /// Times real time a preset must keep (2 by default).
    pub margin: f32,
}

impl AdaptivePresets {
    /// The rule for each of `workers` segment-parallel workers, whose
    /// speeds are learned per worker: together they keep the margin, and
    /// each keeps `WORKER_MARGIN`; never stricter than for one ffmpeg.
    #[must_use]
    pub fn for_workers(self, workers: usize) -> Self {
        if workers <= 1 {
            return self;
        }
        #[expect(clippy::cast_precision_loss, reason = "a handful of workers")]
        let share = self.margin / workers as f32;
        Self {
            margin: share.max(WORKER_MARGIN).min(self.margin),
        }
    }

    /// The preset for an encode like `key` (whose preset is ignored) that
    /// Jellyfin would run at `default`.
    #[must_use]
    pub fn choose(
        &self,
        speeds: &EncoderSpeeds,
        key: &SpeedKey,
        default: EncoderPreset,
    ) -> PresetChoice {
        let keep = |reason: String| PresetChoice {
            preset: default,
            reason,
        };
        let ladder = ladder(&key.encoder);
        let Some(start) = ladder.iter().position(|preset| *preset == default) else {
            return keep(format!("{} is outside the ladder", default.x26x_name()));
        };
        let Some(known) = speeds.speed(&key.with_preset(default)) else {
            return keep(format!("nothing learned for {} yet", default.x26x_name()));
        };
        if known.speed < self.margin {
            return keep(format!(
                "{} runs at {:.2}x, below the {:.2}x margin",
                default.x26x_name(),
                known.speed,
                self.margin
            ));
        }
        let mut chosen = default;
        let mut speed = known.speed;
        let mut reason = format!("{} runs at {speed:.2}x", default.x26x_name());
        for preset in ladder.iter().copied().skip(start + 1) {
            match speeds.speed(&key.with_preset(preset)) {
                Some(learned) if learned.speed >= self.margin => {
                    chosen = preset;
                    speed = learned.speed;
                    reason = format!("{} runs at {speed:.2}x", preset.x26x_name());
                }
                Some(learned) => {
                    reason = format!(
                        "{reason}; {} runs at {:.2}x, below the {:.2}x margin",
                        preset.x26x_name(),
                        learned.speed,
                        self.margin
                    );
                    break;
                }
                None if speed >= self.margin * EXPLORE_HEADROOM => {
                    chosen = preset;
                    reason = format!("{reason}; trying {} for the first time", preset.x26x_name());
                    break;
                }
                None => {
                    reason = format!(
                        "{reason}; too little headroom to try {}",
                        preset.x26x_name()
                    );
                    break;
                }
            }
        }
        PresetChoice {
            preset: chosen,
            reason,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::AdaptivePresets;
    use crate::encoder_preset::EncoderPreset;
    use crate::encoder_speeds::EncoderSpeeds;
    use crate::encoder_speeds::SpeedKey;

    fn key(height: i32) -> SpeedKey {
        SpeedKey {
            height_class: SpeedKey::height_class(height),
            source_codec: "h264".to_owned(),
            encoder: "libx264".to_owned(),
            preset: EncoderPreset::Veryfast,
            others: 0,
            workers: 1,
        }
    }

    /// This container's speeds on grainy content (docs/performance.md).
    fn measured() -> EncoderSpeeds {
        let speeds = EncoderSpeeds::default();
        for (height, preset, speed) in [
            (720, EncoderPreset::Veryfast, 3.77),
            (720, EncoderPreset::Faster, 2.94),
            (720, EncoderPreset::Fast, 2.94),
            (720, EncoderPreset::Medium, 2.98),
            (1080, EncoderPreset::Veryfast, 1.88),
            (1080, EncoderPreset::Faster, 1.77),
            (1080, EncoderPreset::Fast, 1.74),
            (1080, EncoderPreset::Medium, 1.7),
        ] {
            speeds.record(key(height).with_preset(preset), speed);
        }
        speeds
    }

    #[test]
    fn slower_where_the_host_has_room() {
        let rule = AdaptivePresets { margin: 2.0 };
        let speeds = measured();
        let hd = rule.choose(&speeds, &key(720), EncoderPreset::Veryfast);
        assert_eq!(hd.preset, EncoderPreset::Medium, "{}", hd.reason);
        let full_hd = rule.choose(&speeds, &key(1080), EncoderPreset::Veryfast);
        assert_eq!(
            full_hd.preset,
            EncoderPreset::Veryfast,
            "{}",
            full_hd.reason
        );
        assert!(
            full_hd.reason.contains("below the 2.00x margin"),
            "{}",
            full_hd.reason
        );
    }

    #[test]
    fn learning_steps() {
        let rule = AdaptivePresets { margin: 2.0 };
        let speeds = EncoderSpeeds::default();
        let fresh = rule.choose(&speeds, &key(720), EncoderPreset::Veryfast);
        assert_eq!(fresh.preset, EncoderPreset::Veryfast, "{}", fresh.reason);
        speeds.record(key(720), 3.0);
        let next = rule.choose(&speeds, &key(720), EncoderPreset::Veryfast);
        assert_eq!(
            next.preset,
            EncoderPreset::Faster,
            "one step tried: {}",
            next.reason
        );
        speeds.record(key(720).with_preset(EncoderPreset::Faster), 2.2);
        let held = rule.choose(&speeds, &key(720), EncoderPreset::Veryfast);
        assert_eq!(
            held.preset,
            EncoderPreset::Faster,
            "no headroom for fast: {}",
            held.reason
        );
        let slow_default = rule.choose(&speeds, &key(720), EncoderPreset::Slow);
        assert_eq!(
            slow_default.preset,
            EncoderPreset::Slow,
            "outside the ladder"
        );
    }

    #[test]
    fn x265_steps_from_veryfast_to_fast() {
        let rule = AdaptivePresets { margin: 2.0 };
        let speeds = EncoderSpeeds::default();
        let x265 = SpeedKey {
            encoder: "libx265".to_owned(),
            ..key(1080)
        };
        speeds.record(x265.clone(), 3.0);
        let next = rule.choose(&speeds, &x265, EncoderPreset::Veryfast);
        assert_eq!(next.preset, EncoderPreset::Fast, "{}", next.reason);
        speeds.record(key(1080), 3.0);
        let x264 = rule.choose(&speeds, &key(1080), EncoderPreset::Veryfast);
        assert_eq!(x264.preset, EncoderPreset::Faster, "{}", x264.reason);
        // Speeds learned at faster before are passed over.
        speeds.record(x265.with_preset(EncoderPreset::Faster), 3.0);
        speeds.record(x265.with_preset(EncoderPreset::Fast), 2.5);
        let learned = rule.choose(&speeds, &x265, EncoderPreset::Veryfast);
        assert_eq!(learned.preset, EncoderPreset::Medium, "{}", learned.reason);
    }

    #[test]
    fn workers_keep_the_margin_together() {
        let rule = AdaptivePresets { margin: 2.0 };
        assert_eq!(rule.for_workers(1), rule, "one ffmpeg");
        let margin = |workers: usize| rule.for_workers(workers).margin;
        assert!((margin(3) - 1.25).abs() < 1e-6, "each outruns playback");
        assert!((margin(2) - 1.25).abs() < 1e-6);
        let strict = AdaptivePresets { margin: 4.0 };
        assert!(
            (strict.for_workers(2).margin - 2.0).abs() < 1e-6,
            "4x together"
        );
        let loose = AdaptivePresets { margin: 1.2 };
        assert!(
            (loose.for_workers(3).margin - 1.2).abs() < 1e-6,
            "never stricter than one ffmpeg"
        );

        // A group of three whose workers ran veryfast at 2x and faster at
        // 1.7x each (5.1x together): fast is tried next, where one ffmpeg
        // at 1.7x keeps veryfast.
        let speeds = EncoderSpeeds::default();
        let group = SpeedKey {
            workers: 3,
            ..key(1080)
        };
        speeds.record(group.clone(), 2.0);
        speeds.record(group.with_preset(EncoderPreset::Faster), 1.7);
        let chosen = rule
            .for_workers(3)
            .choose(&speeds, &group, EncoderPreset::Veryfast);
        assert_eq!(chosen.preset, EncoderPreset::Fast, "{}", chosen.reason);
        speeds.record(key(1080), 1.7);
        let single = rule.choose(&speeds, &key(1080), EncoderPreset::Veryfast);
        assert_eq!(single.preset, EncoderPreset::Veryfast, "{}", single.reason);
    }
}
