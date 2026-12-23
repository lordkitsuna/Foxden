//! The H.264, HEVC or AV1 stream a GPU transcode of a job writes.

use foxden_gpu::ColourPrimaries;
use foxden_gpu::EncodeSettings;
use foxden_gpu::FrameRate;
use foxden_gpu::MAX_KEYFRAME_INTERVAL;
use foxden_gpu::MatrixCoefficients;
use foxden_gpu::RateControl;
use foxden_gpu::ToneMapAlgorithm;
use foxden_gpu::TransferCharacteristics;
use foxden_gpu::VideoColour;

use crate::colour_codes::ColourCodes;
use crate::encoding_job::EncodingJob;
use crate::gpu_encode::GpuEncode;
use crate::gpu_encode::GpuOutputCodec;
use crate::video_encoding_settings::ToneMapping;

/// H.273's "unspecified", for codes beyond a byte.
const UNSPECIFIED: u8 = 2;

/// Seconds between keyframes the encoder places itself; every segment
/// also starts with one.
const KEYFRAME_SECONDS: u32 = 10;

/// The encode quality level of H.264 and AV1 for a playback alone on the
/// GPU. On RADV it gains about 0.2 dB PSNR and 1 VMAF point (H.264) for
/// 30 % of the encoder's speed, half of it for AV1; HEVC's levels change
/// only its rate control there (docs/performance.md).
const ALONE_QUALITY_LEVEL: u32 = 2;

/// The encode quality level for `codec`: `ALONE_QUALITY_LEVEL` for H.264
/// and AV1 while the playback is `alone` on the GPU (with others, the
/// encoder's time is theirs too), else the driver's default, 0.
#[must_use]
pub fn quality_level(codec: GpuOutputCodec, alone: bool) -> u32 {
    match codec {
        GpuOutputCodec::H264 | GpuOutputCodec::Av1 if alone => ALONE_QUALITY_LEVEL,
        GpuOutputCodec::H264 | GpuOutputCodec::Av1 | GpuOutputCodec::Hevc => 0,
    }
}

/// The encode for `job`: its output size (made even), the source's frame
/// rate and colours, its video bitrate as the average and the peak.
///
/// # Errors
/// Why the GPU does not take the job: no output size or bitrate, or a
/// frame rate change.
pub fn encode_settings(
    job: &EncodingJob,
    frame_rate: FrameRate,
    colour: VideoColour,
) -> Result<EncodeSettings, String> {
    let (width, height) = job
        .output_size()
        .ok_or_else(|| "no output size".to_owned())?;
    let even = |value: i32| {
        u32::try_from(value)
            .ok()
            .map(|value| value & !1)
            .filter(|value| *value > 0)
    };
    let (Some(width), Some(height)) = (even(width), even(height)) else {
        return Err(format!("an output size of {width}x{height}"));
    };
    let source_rate = f64::from(frame_rate.numerator) / f64::from(frame_rate.denominator.max(1));
    if let Some(target) = job.target_framerate()
        && f64::from(target) + 0.5 < source_rate
    {
        return Err(format!(
            "a frame rate change ({source_rate:.3} to {target}) is not done on the GPU yet"
        ));
    }
    let bitrate = job
        .output_video_bitrate
        .and_then(|bitrate| u64::try_from(bitrate).ok())
        .filter(|bitrate| *bitrate > 0)
        .ok_or_else(|| "no video bitrate".to_owned())?;
    let per_second = frame_rate.numerator.div_ceil(frame_rate.denominator.max(1));
    let keyframe_interval = per_second
        .saturating_mul(KEYFRAME_SECONDS)
        .clamp(1, MAX_KEYFRAME_INTERVAL);
    Ok(EncodeSettings {
        width,
        height,
        frame_rate,
        keyframe_interval,
        // Jellyfin caps its encoders at the bitrate (`-maxrate`).
        rate_control: RateControl::VariableBitrate {
            average_bits_per_second: bitrate,
            max_bits_per_second: bitrate,
        },
        colour,
        quality_level: 0,
    })
}

/// The GPU encode for `job` from a source in `source_colour`: HDR
/// sources (PQ or HLG) are tone mapped to BT.709 with `tone_mapping`'s
/// algorithm (every Jellyfin name is known; BT.2390 otherwise).
///
/// # Errors
/// As `encode_settings`, or the job's output codec is not encoded on
/// the GPU.
pub fn gpu_encode(
    job: &EncodingJob,
    frame_rate: FrameRate,
    source_colour: VideoColour,
    tone_mapping: &ToneMapping,
) -> Result<GpuEncode, String> {
    Ok(GpuEncode {
        codec: output_codec(job)?,
        settings: encode_settings(job, frame_rate, output_colour(source_colour))?,
        source_colour,
        tone_mapping: tone_mapping
            .algorithm
            .parse::<ToneMapAlgorithm>()
            .unwrap_or_default(),
    })
}

/// The codec `job` asks to encode, if the GPU encodes it (H.264, HEVC
/// or AV1).
///
/// # Errors
/// The GPU does not encode the codec.
pub fn output_codec(job: &EncodingJob) -> Result<GpuOutputCodec, String> {
    let codec = job.output_video_codec.as_deref().unwrap_or_default();
    match codec.to_ascii_lowercase().as_str() {
        "h264" => Ok(GpuOutputCodec::H264),
        "hevc" | "h265" => Ok(GpuOutputCodec::Hevc),
        "av1" => Ok(GpuOutputCodec::Av1),
        _ => Err(format!("{codec} video is not encoded on the GPU yet")),
    }
}

/// The colours a source in `source` is encoded in: HDR (PQ or HLG) is
/// tone mapped to BT.709, SDR keeps its own.
#[must_use]
pub fn output_colour(source: VideoColour) -> VideoColour {
    if matches!(source.transfer, TransferCharacteristics(16 | 18)) {
        VideoColour::BT709
    } else {
        source
    }
}

/// A frame rate written as ffprobe does ("24000/1001").
#[must_use]
pub fn frame_rate(text: &str) -> Option<FrameRate> {
    let (numerator, denominator) = text.split_once('/')?;
    let numerator: u32 = numerator.parse().ok()?;
    let denominator: u32 = denominator.parse().ok()?;
    (numerator > 0 && denominator > 0).then_some(FrameRate {
        numerator,
        denominator,
    })
}

/// H.273 codes as the GPU pipeline takes them.
#[must_use]
pub fn video_colour(codes: ColourCodes) -> VideoColour {
    let byte = |code: u16| u8::try_from(code).unwrap_or(UNSPECIFIED);
    VideoColour {
        primaries: ColourPrimaries(byte(codes.primaries)),
        transfer: TransferCharacteristics(byte(codes.transfer)),
        matrix: MatrixCoefficients(byte(codes.matrix)),
        full_range: codes.full_range,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_rates_read_as_fractions() {
        assert_eq!(
            frame_rate("24000/1001"),
            Some(FrameRate {
                numerator: 24000,
                denominator: 1001
            })
        );
        assert_eq!(frame_rate("0/0"), None);
        assert_eq!(frame_rate("25"), None);
    }

    #[test]
    fn h264_and_av1_take_a_better_level_only_alone() {
        for codec in [GpuOutputCodec::H264, GpuOutputCodec::Av1] {
            assert_eq!(quality_level(codec, true), 2, "{codec:?} alone");
            assert_eq!(quality_level(codec, false), 0, "{codec:?} shared");
        }
        // HEVC's levels change only its rate control.
        assert_eq!(quality_level(GpuOutputCodec::Hevc, true), 0);
        assert_eq!(quality_level(GpuOutputCodec::Hevc, false), 0);
    }
}
