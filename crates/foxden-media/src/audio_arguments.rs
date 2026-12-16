//! `AudioArguments`: ffmpeg's audio options for a job as Jellyfin builds
//! them: the encoder (`GetAudioEncoder`), bit rate or VBR quality
//! (`GetAudioVbrModeParam`), channels, sample rate and the stereo downmix
//! filter (`GetAudioFilterParam`), for HLS
//! (`DynamicHlsController.GetAudioArguments`) and progressive output
//! (`GetProgressiveVideoAudioArguments`,
//! `GetProgressiveAudioFullCommandLine`). Arguments are kept as separate
//! words, never one quoted string.

use crate::down_mix_algorithm::DownMixAlgorithm;
use crate::encoding_job::COPY;
use crate::encoding_job::EncodingJob;

/// Codecs whose bit rate is the source's (`LosslessAudioCodecs`).
pub const LOSSLESS_AUDIO: [&str; 5] = ["alac", "ape", "flac", "mlp", "truehd"];
/// Encoders that cannot write more channels than these
/// (`_audioTranscodeChannelLookup`); others stop at 8.
const ENCODER_CHANNEL_LIMITS: [(&str, i32); 7] = [
    ("libmp3lame", 2),
    ("libfdk_aac", 6),
    ("ac3", 6),
    ("eac3", 6),
    ("dca", 6),
    ("mlp", 6),
    ("truehd", 6),
];
/// The first ffmpeg whose mp4 muxer takes FLAC without `-strict -2`.
const FLAC_IN_MP4_VERSION: [u32; 2] = [6, 0];

/// The `EncodingOptions` the audio arguments read.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AudioEncodingSettings {
    pub down_mix: DownMixAlgorithm,
    /// `DownMixAudioBoost`: a volume factor after the downmix.
    pub down_mix_boost: f64,
    pub enable_audio_vbr: bool,
}

impl Default for AudioEncodingSettings {
    /// Jellyfin's defaults with Dave750 (ADR 0011).
    fn default() -> Self {
        Self {
            down_mix: DownMixAlgorithm::Dave750,
            down_mix_boost: 2.0,
            enable_audio_vbr: false,
        }
    }
}

/// `GetAudioEncoder` for jellyfin-ffmpeg (which has neither `aac_at` nor
/// `libfdk_aac`): codec names outside `[a-zA-Z0-9-._,|]{0,40}` mean AAC.
#[must_use]
pub fn audio_encoder(codec: &str) -> String {
    let valid = codec.len() <= 40
        && codec
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-._,|".contains(&byte));
    let codec = if valid { codec } else { "aac" };
    match codec.to_ascii_lowercase().as_str() {
        "mp3" => "libmp3lame".to_owned(),
        "vorbis" => "libvorbis".to_owned(),
        "opus" => "libopus".to_owned(),
        "dts" => "dca".to_owned(),
        other => other.to_owned(),
    }
}

/// The label of the first step `value` is below, else `last`.
fn step(value: i32, steps: &[(i32, &'static str)], last: &'static str) -> &'static str {
    for (below, label) in steps {
        if value < *below {
            return label;
        }
    }
    last
}

/// The most channels `encoder` writes.
#[must_use]
pub fn encoder_channel_limit(encoder: &str) -> i32 {
    ENCODER_CHANNEL_LIMITS
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(encoder))
        .map_or(8, |(_, limit)| *limit)
}

/// `GetAudioVbrModeParam`: the VBR options for encoders that have them.
#[must_use]
pub fn vbr_parameters(encoder: &str, bitrate: i32, channels: i32) -> Option<Vec<String>> {
    let per_channel = bitrate / channels.max(1);
    let words =
        |pairs: &[&str]| -> Vec<String> { pairs.iter().map(|word| (*word).to_owned()).collect() };
    match encoder.to_ascii_lowercase().as_str() {
        "libfdk_aac" => {
            let mode = step(
                per_channel,
                &[(32_000, "1"), (48_000, "2"), (64_000, "3"), (96_000, "4")],
                "5",
            );
            Some(words(&["-vbr:a", mode]))
        }
        "libmp3lame" if per_channel > 48_000 && per_channel < 122_500 => {
            let quality = step(
                per_channel,
                &[(64_000, "6"), (88_000, "4"), (112_000, "2")],
                "0",
            );
            Some(words(&["-qscale:a", quality]))
        }
        "libmp3lame" => Some(words(&["-abr:a", "1", "-b:a", &bitrate.to_string()])),
        "aac_at" => Some(words(&[
            "-aac_at_mode:a",
            "2",
            "-b:a",
            &bitrate.to_string(),
        ])),
        "libvorbis" => {
            let quality = step(
                per_channel,
                &[(40_000, "0"), (56_000, "2"), (80_000, "4"), (112_000, "6")],
                "8",
            );
            Some(words(&["-qscale:a", quality]))
        }
        _ => None,
    }
}

/// The audio options of one job.
#[derive(Debug, Clone, Copy)]
pub struct AudioArguments<'a> {
    pub job: &'a EncodingJob,
    pub settings: AudioEncodingSettings,
    /// The ffmpeg version (`-strict -2` for FLAC in MP4 before 6.0).
    pub ffmpeg_version: &'a [u32],
}

impl AudioArguments<'_> {
    fn encoder(&self) -> String {
        audio_encoder(self.job.output_audio_codec.as_deref().unwrap_or_default())
    }

    /// Whether the downmix filter will mix to stereo, so `-ac` is left
    /// out (`useDownMixAlgorithm`).
    fn uses_down_mix_filter(&self) -> bool {
        self.job
            .audio_stream
            .as_ref()
            .is_some_and(|stream| self.settings.down_mix.filter_for(stream).is_some())
    }

    /// The bit rate, or the VBR options when enabled (`-ab` otherwise).
    fn bitrate(&self, encoder: &str, lossless_check: &str, arguments: &mut Vec<String>) {
        let Some(bitrate) = self.job.output_audio_bitrate else {
            return;
        };
        if LOSSLESS_AUDIO
            .iter()
            .any(|codec| codec.eq_ignore_ascii_case(lossless_check))
        {
            return;
        }
        let channels = self.job.output_audio_channels.unwrap_or(2);
        let vbr = vbr_parameters(encoder, bitrate, channels);
        match vbr {
            Some(vbr)
                if self.settings.enable_audio_vbr && self.job.request.enable_audio_vbr_encoding =>
            {
                arguments.extend(vbr);
            }
            _ => arguments.extend(["-ab".to_owned(), bitrate.to_string()]),
        }
    }

    /// `GetAudioFilterParam` (the subtitle timestamp shift comes with
    /// burn-in, P12.4): the downmix filter and the boost for stereo out
    /// of more channels.
    #[must_use]
    pub fn filters(&self) -> Vec<String> {
        let mut filters = Vec::new();
        if let Some(stream) = &self.job.audio_stream
            && self.job.output_audio_channels == Some(2)
            && stream.audio.channels.is_some_and(|channels| channels > 2)
        {
            if let Some(filter) = self.settings.down_mix.filter_for(stream) {
                filters.push(filter);
            }
            #[expect(clippy::float_cmp, reason = "Jellyfin's Equals(1)")]
            if self.settings.down_mix_boost != 1.0 {
                filters.push(format!("volume={}", self.settings.down_mix_boost));
            }
        }
        if self.job.burnt_text_subtitle().is_some()
            && let Some(seconds) = self.job.subtitle_shift_seconds()
        {
            filters.push(format!("asetpts=PTS-{seconds}/TB"));
        }
        if filters.is_empty() {
            return Vec::new();
        }
        vec!["-af".to_owned(), filters.join(",")]
    }

    /// `DynamicHlsController.GetAudioArguments`.
    #[must_use]
    pub fn hls(&self) -> Vec<String> {
        let job = self.job;
        let Some(stream) = &job.audio_stream else {
            return Vec::new();
        };
        let encoder = self.encoder();
        let mut extras = self.bitstream_arguments();
        extras.extend(self.strict_arguments());
        if !job.is_video_request {
            let mut arguments = vec!["-vn".to_owned(), "-acodec".to_owned(), encoder.clone()];
            arguments.extend(extras);
            if encoder == COPY {
                return arguments;
            }
            self.bitrate(
                &encoder,
                job.actual_audio_codec().unwrap_or_default(),
                &mut arguments,
            );
            if let Some(channels) = job.output_audio_channels {
                arguments.extend(["-ac".to_owned(), channels.to_string()]);
            }
            if let Some(rate) = job.output_audio_sample_rate() {
                arguments.extend(["-ar".to_owned(), rate.to_string()]);
            }
            return arguments;
        }
        let mut arguments = vec!["-codec:a:0".to_owned(), encoder.clone()];
        arguments.extend(extras);
        if encoder == COPY {
            if job.copies_video() && job.breaks_on_non_key_frames() {
                arguments.extend(["-copypriorss:a:0".to_owned(), "0".to_owned()]);
            }
            return arguments;
        }
        if let Some(channels) = job.output_audio_channels
            && (channels != 2 || (stream.audio.channels.is_some() && !self.uses_down_mix_filter()))
        {
            arguments.extend(["-ac".to_owned(), channels.to_string()]);
        }
        self.bitrate(
            &encoder,
            job.actual_audio_codec().unwrap_or_default(),
            &mut arguments,
        );
        if let Some(rate) = job.output_audio_sample_rate() {
            arguments.extend(["-ar".to_owned(), rate.to_string()]);
        } else if stream.codec_tag.as_deref() == Some("ac-4") {
            // AC-4's odd sample rates fail most encoders.
            arguments.extend(["-ar".to_owned(), "48000".to_owned()]);
        }
        arguments.extend(self.filters());
        arguments
    }

    /// `GetAudioBitStreamArguments`: `aac_adtstoasc` for AAC from MPEG-TS
    /// (or raw AAC, or HLS) sources into fMP4 segments.
    fn bitstream_arguments(&self) -> Vec<String> {
        let job = self.job;
        let segment_mp4 = job
            .request
            .segment_container
            .as_deref()
            .is_some_and(|container| container.eq_ignore_ascii_case("mp4"));
        let source = job.media_source.container.as_deref().unwrap_or_default();
        let from_stream = ["ts", "aac", "hls"]
            .iter()
            .any(|container| container.eq_ignore_ascii_case(source));
        let aac = job.audio_stream.as_ref().is_some_and(|stream| {
            stream
                .codec
                .as_deref()
                .is_some_and(|codec| codec.to_ascii_lowercase().contains("aac"))
        });
        if segment_mp4 && from_stream && aac {
            vec!["-bsf:a".to_owned(), "aac_adtstoasc".to_owned()]
        } else {
            Vec::new()
        }
    }

    /// `-strict -2` for codecs the mp4 muxer calls experimental.
    fn strict_arguments(&self) -> Vec<String> {
        let codec = self
            .job
            .actual_audio_codec()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let experimental = matches!(codec.as_str(), "opus" | "dts" | "truehd")
            || (codec == "flac" && self.ffmpeg_version < FLAC_IN_MP4_VERSION.as_slice());
        if experimental {
            vec!["-strict".to_owned(), "-2".to_owned()]
        } else {
            Vec::new()
        }
    }

    /// `GetProgressiveVideoAudioArguments`.
    #[must_use]
    pub fn progressive_video(&self) -> Vec<String> {
        let job = self.job;
        if job.audio_stream.is_none() && job.video_stream.is_some() {
            return Vec::new();
        }
        let encoder = self.encoder();
        let mut arguments = vec!["-codec:a:0".to_owned(), encoder.clone()];
        if encoder == COPY {
            return arguments;
        }
        if let Some(channels) = job.output_audio_channels
            && !self.uses_down_mix_filter()
        {
            arguments.extend(["-ac".to_owned(), channels.to_string()]);
        }
        self.bitrate(&encoder, &encoder, &mut arguments);
        if let Some(rate) = job.output_audio_sample_rate() {
            arguments.extend(["-ar".to_owned(), rate.to_string()]);
        }
        arguments.extend(self.filters());
        arguments
    }

    /// The audio options of `GetProgressiveAudioFullCommandLine` (its
    /// `-movflags` belong to the whole command line).
    #[must_use]
    pub fn progressive_audio(&self) -> Vec<String> {
        let job = self.job;
        let output_codec = job.output_audio_codec.clone().unwrap_or_default();
        let encoder = self.encoder();
        let mut arguments = Vec::new();
        self.bitrate(&encoder, &output_codec, &mut arguments);
        if let Some(channels) = job.output_audio_channels {
            arguments.extend(["-ac".to_owned(), channels.to_string()]);
        }
        if !output_codec.is_empty() {
            arguments.extend(["-acodec".to_owned(), encoder.clone()]);
        }
        if let Some(format) = encoder.strip_prefix("pcm_") {
            arguments.extend(["-f".to_owned(), format.to_owned()]);
            // Jellyfin passes the requested bit rate as the sample rate
            // (and an empty `-ar` without one, which ffmpeg refuses).
            if let Some(rate) = job.request.audio_bit_rate {
                arguments.extend(["-ar".to_owned(), rate.to_string()]);
            }
        }
        if !output_codec.eq_ignore_ascii_case("opus")
            && let Some(rate) = job.output_audio_sample_rate()
        {
            // Rounded up to a rate Opus would take (for every codec but
            // Opus, as in Jellyfin).
            let rate = [8000, 12_000, 16_000, 24_000]
                .into_iter()
                .find(|allowed| rate <= *allowed)
                .unwrap_or(48_000);
            arguments.extend(["-ar".to_owned(), rate.to_string()]);
        }
        arguments
    }
}
