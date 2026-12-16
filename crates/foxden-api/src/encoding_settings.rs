//! `EncodingSettings`: the keys of `encoding.toml` that ffmpeg jobs read,
//! each `None` when missing, so that a missing key takes Jellyfin's
//! default (`EncodingOptions`' constructor) rather than the zero the
//! generated DTO's `Default` gives: a zero `DownMixAudioBoost` would be
//! `volume=0`. The downmix default is Dave750 (ADR 0011).

use foxden_media::audio_arguments::AudioEncodingSettings;
use foxden_media::command_line::TranscodeSettings;
use foxden_media::down_mix_algorithm::DownMixAlgorithm;
use foxden_media::encoder_preset;
use foxden_media::job_pacing::PacingSettings;
use foxden_media::video_encoding_settings;
use foxden_media::video_encoding_settings::ToneMapping;
use foxden_media::video_encoding_settings::VideoEncodingSettings;
use foxden_model::generated::enums::DeinterlaceMethod;
use foxden_model::generated::enums::DownMixStereoAlgorithms;
use foxden_model::generated::enums::EncoderPreset;
use foxden_model::generated::enums::TonemappingAlgorithm;
use foxden_model::generated::enums::TonemappingRange;
use serde::Deserialize;

use crate::ConfigStore;

/// The keys read, as `encoding.toml` names them.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct EncodingSettings {
    pub down_mix_stereo_algorithm: Option<DownMixStereoAlgorithms>,
    pub down_mix_audio_boost: Option<f64>,
    pub enable_audio_vbr: Option<bool>,
    pub encoder_preset: Option<EncoderPreset>,
    pub h264_crf: Option<i32>,
    pub h265_crf: Option<i32>,
    pub deinterlace_method: Option<DeinterlaceMethod>,
    pub deinterlace_double_rate: Option<bool>,
    pub encoding_thread_count: Option<i32>,
    pub max_muxing_queue_size: Option<i32>,
    pub enable_throttling: Option<bool>,
    pub throttle_delay_seconds: Option<i32>,
    pub enable_segment_deletion: Option<bool>,
    pub segment_keep_seconds: Option<i32>,
    pub tonemapping_algorithm: Option<TonemappingAlgorithm>,
    pub tonemapping_desat: Option<f64>,
    pub tonemapping_peak: Option<f64>,
    pub tonemapping_param: Option<f64>,
    pub tonemapping_range: Option<TonemappingRange>,
    pub allow_hevc_encoding: Option<bool>,
    pub allow_av1_encoding: Option<bool>,
}

impl EncodingSettings {
    /// The settings in `config`'s `encoding.toml`; Jellyfin's defaults
    /// when it cannot be read (the error is logged).
    #[must_use]
    pub fn read(config: &ConfigStore) -> Self {
        config.encoding_as().unwrap_or_else(|error| {
            tracing::error!("{error}; using the default encoding settings");
            Self::default()
        })
    }

    /// The command lines' settings.
    #[must_use]
    pub fn transcode(&self) -> TranscodeSettings {
        let defaults = TranscodeSettings::default();
        let audio_defaults = AudioEncodingSettings::default();
        let video_defaults = VideoEncodingSettings::default();
        TranscodeSettings {
            audio: AudioEncodingSettings {
                down_mix: self
                    .down_mix_stereo_algorithm
                    .map_or(audio_defaults.down_mix, down_mix),
                down_mix_boost: self
                    .down_mix_audio_boost
                    .unwrap_or(audio_defaults.down_mix_boost),
                enable_audio_vbr: self
                    .enable_audio_vbr
                    .unwrap_or(audio_defaults.enable_audio_vbr),
            },
            video: VideoEncodingSettings {
                encoder_preset: self.encoder_preset.map(preset),
                h264_crf: self.h264_crf.unwrap_or(video_defaults.h264_crf),
                h265_crf: self.h265_crf.unwrap_or(video_defaults.h265_crf),
                deinterlace_method: match self.deinterlace_method {
                    Some(DeinterlaceMethod::Bwdif) => {
                        video_encoding_settings::DeinterlaceMethod::Bwdif
                    }
                    _ => video_encoding_settings::DeinterlaceMethod::Yadif,
                },
                deinterlace_double_rate: self
                    .deinterlace_double_rate
                    .unwrap_or(video_defaults.deinterlace_double_rate),
                x264_reference_frames: None,
                tone_mapping: self.tone_mapping(),
            },
            encoding_thread_count: self
                .encoding_thread_count
                .unwrap_or(defaults.encoding_thread_count),
            max_muxing_queue_size: self
                .max_muxing_queue_size
                .unwrap_or(defaults.max_muxing_queue_size),
            enable_segment_deletion: self
                .enable_segment_deletion
                .unwrap_or(defaults.enable_segment_deletion),
            ..defaults
        }
    }

    /// The throttler's and segment cleaner's settings.
    #[must_use]
    pub fn pacing(&self) -> PacingSettings {
        let defaults = PacingSettings::default();
        PacingSettings {
            enable_throttling: self.enable_throttling.unwrap_or(defaults.enable_throttling),
            throttle_delay_seconds: self
                .throttle_delay_seconds
                .unwrap_or(defaults.throttle_delay_seconds),
            enable_segment_deletion: self
                .enable_segment_deletion
                .unwrap_or(defaults.enable_segment_deletion),
            segment_keep_seconds: self
                .segment_keep_seconds
                .unwrap_or(defaults.segment_keep_seconds),
        }
    }
}

fn down_mix(algorithm: DownMixStereoAlgorithms) -> DownMixAlgorithm {
    match algorithm {
        DownMixStereoAlgorithms::None => DownMixAlgorithm::None,
        DownMixStereoAlgorithms::Dave750 => DownMixAlgorithm::Dave750,
        DownMixStereoAlgorithms::NightmodeDialogue => DownMixAlgorithm::NightmodeDialogue,
        DownMixStereoAlgorithms::Rfc7845 => DownMixAlgorithm::Rfc7845,
        DownMixStereoAlgorithms::Ac4 => DownMixAlgorithm::Ac4,
    }
}

impl EncodingSettings {
    /// The `Tonemapping*` options, Jellyfin's defaults for missing keys.
    fn tone_mapping(&self) -> ToneMapping {
        let defaults = ToneMapping::default();
        ToneMapping {
            algorithm: self
                .tonemapping_algorithm
                .map_or(defaults.algorithm, TonemappingAlgorithm::as_str),
            desat: self.tonemapping_desat.unwrap_or(defaults.desat),
            peak: self.tonemapping_peak.unwrap_or(defaults.peak),
            param: self.tonemapping_param.unwrap_or(defaults.param),
            range: match self.tonemapping_range {
                Some(TonemappingRange::Tv) => Some("tv"),
                Some(TonemappingRange::Pc) => Some("pc"),
                Some(TonemappingRange::Auto) | None => None,
            },
        }
    }
}

fn preset(preset: EncoderPreset) -> encoder_preset::EncoderPreset {
    use encoder_preset::EncoderPreset as Ours;
    match preset {
        EncoderPreset::Auto => Ours::Auto,
        EncoderPreset::Placebo => Ours::Placebo,
        EncoderPreset::Veryslow => Ours::Veryslow,
        EncoderPreset::Slower => Ours::Slower,
        EncoderPreset::Slow => Ours::Slow,
        EncoderPreset::Medium => Ours::Medium,
        EncoderPreset::Fast => Ours::Fast,
        EncoderPreset::Faster => Ours::Faster,
        EncoderPreset::Veryfast => Ours::Veryfast,
        EncoderPreset::Superfast => Ours::Superfast,
        EncoderPreset::Ultrafast => Ours::Ultrafast,
    }
}

#[cfg(test)]
mod tests {
    use foxden_media::down_mix_algorithm::DownMixAlgorithm;
    use foxden_media::video_encoding_settings::ToneMapping;

    use super::EncodingSettings;

    #[test]
    fn missing_keys_take_jellyfins_defaults() {
        let empty: EncodingSettings = toml::from_str("").expect("empty");
        let settings = empty.transcode();
        assert_eq!(settings.audio.down_mix, DownMixAlgorithm::Dave750);
        assert!(
            (settings.audio.down_mix_boost - 2.0).abs() < f64::EPSILON,
            "boost 2, never 0"
        );
        assert_eq!(settings.video.h264_crf, 23);
        assert_eq!(settings.max_muxing_queue_size, 2048);
        assert_eq!(empty.pacing().throttle_delay_seconds, 180);
        assert_eq!(empty.pacing().segment_keep_seconds, 720);

        let given: EncodingSettings = toml::from_str(
            "DownMixStereoAlgorithm = \"None\"\nDownMixAudioBoost = 1.0\nH264Crf = 20\nEnableThrottling = true\nUnrelatedKey = 3\n",

        )
        .expect("given");
        let settings = given.transcode();
        assert_eq!(
            settings.audio.down_mix,
            DownMixAlgorithm::None,
            "an explicit None stays"
        );
        assert!((settings.audio.down_mix_boost - 1.0).abs() < f64::EPSILON);
        assert_eq!(settings.video.h264_crf, 20);
        assert!(given.pacing().enable_throttling);
    }

    #[test]
    fn tone_mapping_options() {
        let empty: EncodingSettings = toml::from_str("").expect("empty");
        assert_eq!(empty.transcode().video.tone_mapping, ToneMapping::default());
        let given: EncodingSettings = toml::from_str(
            "TonemappingAlgorithm = \"hable\"\nTonemappingRange = \"tv\"\nTonemappingPeak = 1000.0\nTonemappingParam = 0.3\n",
        )
        .expect("given");
        let tone = given.transcode().video.tone_mapping;
        assert_eq!((tone.algorithm, tone.range), ("hable", Some("tv")));
        assert!((tone.peak - 1000.0).abs() < f64::EPSILON);
        assert!((tone.param - 0.3).abs() < f64::EPSILON);
        assert!(tone.desat.abs() < f64::EPSILON, "Jellyfin's 0");
    }
}
