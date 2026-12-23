//! `SamplerBackends`: how a video's pictures are taken (GPU, ffmpeg), and
//! what the samplers need from the file's probe.

use std::path::Path;
use std::path::PathBuf;
#[cfg(feature = "gpu")]
use std::sync::Arc;

use foxden_core::ticks;
use foxden_os::background;
use foxden_probe::ProbeResult;
use foxden_probe::StreamInfo;

use crate::sampling_error::SamplingError;
#[cfg(feature = "gpu")]
use crate::shared_gpu::SharedGpu;
use crate::video_encoding_settings::ToneMapping;

/// How pictures can be made.
#[derive(Debug, Clone, Default)]
pub struct SamplerBackends {
    /// The GPU, when the startup probe found one.
    #[cfg(feature = "gpu")]
    pub gpu: Option<Arc<SharedGpu>>,
    /// The ffmpeg binary.
    pub ffmpeg: Option<PathBuf>,
    /// Whether ffmpeg has `tonemapx` (HDR is left as it is otherwise).
    pub tonemapx: bool,
    /// How HDR is tone mapped (the encoding options').
    pub tone_mapping: ToneMapping,
}

/// Probes `path` natively (on a blocking thread) for its streams and
/// keyframes.
pub(crate) async fn probe(path: &Path) -> Result<ProbeResult, SamplingError> {
    let path = path.to_path_buf();
    background::spawn_blocking(move || foxden_probe::probe_file(&path))
        .await
        .map_err(|error| SamplingError::Probe(error.to_string()))?
        .map_err(|error| SamplingError::Probe(error.to_string()))
}

/// Whether the stream is HDR (PQ or HLG), to be tone mapped.
pub(crate) fn is_hdr(video: &StreamInfo) -> bool {
    matches!(
        video.color_transfer.as_deref(),
        Some("smpte2084" | "arib-std-b67")
    )
}

/// The most a sample aspect ratio stretches or squeezes a picture: real
/// ones are near 1 (anamorphic DVD 32:27, 2:1 at most), but the ratio
/// comes from the file, and the pictures' buffers are sized from it.
const MAX_STRETCH: u64 = 16;

/// The longest side a picture sampled from a video is made with:
/// above 8K, a frame's buffer alone passes a quarter gigabyte.
pub(crate) const MAX_PICTURE_SIDE: u32 = 8192;

/// A coded width stretched by a sample aspect ratio (`num:den`), by no
/// more than [`MAX_STRETCH`] either way.
pub(crate) fn display_width(coded_width: u32, sample_aspect_ratio: Option<&str>) -> u32 {
    let ratio = sample_aspect_ratio.and_then(|text| {
        let (numerator, denominator) = text.split_once(':')?;
        let numerator: u64 = numerator.parse().ok()?;
        let denominator: u64 = denominator.parse().ok()?;
        (numerator > 0 && denominator > 0).then_some((numerator, denominator))
    });
    match ratio {
        Some((numerator, denominator)) => {
            let coded = u64::from(coded_width);
            let stretched =
                (coded * numerator / denominator).clamp(coded / MAX_STRETCH, coded * MAX_STRETCH);
            u32::try_from(stretched).unwrap_or(u32::MAX)
        }
        None => coded_width,
    }
}

/// Seconds as ffprobe writes them, in ticks.
pub(crate) fn seconds_ticks(text: Option<&str>) -> Option<i64> {
    let seconds: f64 = text?.parse().ok()?;
    Some(ticks::from_seconds(seconds))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_read_as_ticks() {
        assert_eq!(seconds_ticks(Some("180.013000")), Some(1_800_130_000));
        assert_eq!(seconds_ticks(None), None);
    }

    #[test]
    fn sample_aspect_ratios_stretch_the_width() {
        assert_eq!(display_width(720, Some("32:27")), 853);
        assert_eq!(display_width(1920, Some("1:1")), 1920);
        assert_eq!(display_width(1920, Some("0:1")), 1920, "unknown");
        assert_eq!(display_width(1920, None), 1920);
        assert_eq!(
            display_width(1920, Some("65535:1")),
            1920 * 16,
            "stretched at most 16 times"
        );
        assert_eq!(
            display_width(1920, Some("1:65535")),
            120,
            "squeezed at most 16 times"
        );
    }
}
