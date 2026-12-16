//! The output bit rates of an encode, as Jellyfin's `EncodingHelper`
//! computes them: `GetAudioBitrateParam`, `GetVideoBitrateParamValue`,
//! `GetMinBitrate` and `ScaleBitrate`.

use foxden_core::MediaStream;

use crate::encoding_request::EncodingRequest;

/// `GetAudioBitrateParam`.
pub(crate) fn audio_bitrate(
    requested: Option<i32>,
    codec: &str,
    stream: &MediaStream,
    output_channels: Option<i32>,
) -> i32 {
    let input = stream.audio.channels.unwrap_or(0);
    let output = output_channels.unwrap_or(0);
    let bitrate = requested.unwrap_or(i32::MAX);
    let per_channel = |high: i32, per: i32, fallback: i32| {
        let chosen = if input >= 6 && (output >= 6 || output == 0) {
            high
        } else if input > 0 && output > 0 {
            output.saturating_mul(per)
        } else if input > 0 {
            input.saturating_mul(per)
        } else {
            fallback
        };
        chosen.min(bitrate)
    };
    match codec.to_ascii_lowercase().as_str() {
        "" | "aac" | "mp3" | "opus" | "vorbis" | "ac3" | "eac3" => {
            per_channel(640_000, 128_000, 384_000)
        }
        "dts" | "dca" => per_channel(768_000, 136_000, 672_000),
        _ => 128_000_i32.saturating_mul(output_channels.or(stream.audio.channels).unwrap_or(2)),
    }
}

/// `GetVideoBitrateParamValue`.
pub(crate) fn video_bitrate(
    request: &EncodingRequest,
    stream: Option<&MediaStream>,
    output_codec: &str,
) -> i32 {
    let mut bitrate = request.video_bit_rate;
    if let Some(stream) = stream {
        let video = &stream.video;
        let upscaling = matches!((request.height, video.height), (Some(asked), Some(source)) if asked > source)
            && matches!((request.width, video.width), (Some(asked), Some(source)) if asked > source);
        if !upscaling && let (Some(asked), Some(source)) = (bitrate, stream.bit_rate) {
            bitrate = Some(min_bitrate(source, asked));
        }
        if let Some(value) = bitrate {
            let scaled = scale_bitrate(
                value,
                stream.codec.as_deref().unwrap_or_default(),
                output_codec,
            );
            bitrate = Some(
                request
                    .video_bit_rate
                    .map_or(scaled, |limit| scaled.min(limit)),
            );
        }
    }
    bitrate.unwrap_or(0).min(i32::MAX / 2)
}

/// `GetMinBitrate`: low source bit rates are raised before the minimum.
fn min_bitrate(source: i32, requested: i32) -> i32 {
    let source = if source <= 2_000_000 {
        round_half_even(f64::from(source) * 2.5)
    } else if source <= 3_000_000 {
        source.saturating_mul(2)
    } else {
        source
    };
    source.min(requested)
}

/// `GetVideoBitrateScaleFactor`.
fn scale_factor(codec: &str) -> f64 {
    match codec.to_ascii_lowercase().as_str() {
        "h265" | "hevc" | "vp9" => 0.6,
        "av1" => 0.5,
        _ => 1.0,
    }
}

/// `ScaleBitrate`.
#[must_use]
pub fn scale_bitrate(bitrate: i32, input_codec: &str, output_codec: &str) -> i32 {
    let mut factor = (scale_factor(output_codec) / scale_factor(input_codec)).max(1.0);
    if bitrate <= 500_000 {
        factor = factor.max(4.0);
    } else if bitrate <= 1_000_000 {
        factor = factor.max(3.0);
    } else if bitrate <= 2_000_000 {
        factor = factor.max(2.5);
    } else if bitrate <= 3_000_000 {
        factor = factor.max(2.0);
    } else if bitrate >= 30_000_000 {
        factor = 1.0;
    }
    round_half_even(factor * f64::from(bitrate))
}

/// `Convert.ToInt32(double)`.
pub(crate) fn round_half_even(value: f64) -> i32 {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "Convert.ToInt32 on values that fit"
    )]
    let rounded = value
        .round_ties_even()
        .clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32;
    rounded
}
