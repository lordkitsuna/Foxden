//! `generate`: a video's trickplay sets, one per width, made in one pass
//! over the file (ADR 0062): the file is probed for its stream
//! and keyframes, a picture taken per interval (`sample_point`), on the
//! GPU when the server has one and ffmpeg otherwise, and every width's
//! sheets filled as the pictures come (`TrickplaySheets`).

use std::path::PathBuf;
#[cfg(feature = "gpu")]
use std::sync::Arc;

use jf_images::ProcessError;
use jf_probe::ProbeResult;
use jf_probe::StreamInfo;

use crate::ffmpeg_frame_sampler;
use crate::ffmpeg_frame_sampler::FfmpegFrameSampler;
use crate::ffmpeg_frame_sampler::FrameSampleError;
use crate::sample_point;
use crate::sample_point::SamplePoint;
use crate::sample_point::SampledPoint;
use crate::sample_point::ThumbnailSize;
#[cfg(feature = "gpu")]
use crate::shared_gpu::SharedGpu;
use crate::trickplay_sheets::SheetLayout;
use crate::trickplay_sheets::SheetSet;
use crate::trickplay_sheets::TrickplaySheets;
use crate::video_encoding_settings::ToneMapping;

/// .NET ticks per second.
const TICKS_PER_SECOND: f64 = 10_000_000.0;

/// What to make.
#[derive(Debug, Clone)]
pub struct TrickplayRequest {
    /// The video file.
    pub path: PathBuf,
    /// The video stream's ffprobe index.
    pub stream: usize,
    /// The configured widths (`WidthResolutions`).
    pub widths: Vec<i32>,
    /// The sheets' layout and the interval.
    pub layout: SheetLayout,
}

/// How pictures can be made.
#[derive(Debug, Clone, Default)]
pub struct TrickplayBackends {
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

/// One width's finished set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneratedSet {
    /// The set's width (the configured one, even, at most the video's).
    pub width: i32,
    /// Its thumbnails' size.
    pub size: ThumbnailSize,
    /// The sheets and what they hold.
    pub sheets: SheetSet,
}

/// Why no sets were made.
#[derive(Debug, thiserror::Error)]
pub enum TrickplayError {
    /// The file cannot be read natively.
    #[error("cannot probe the file: {0}")]
    Probe(String),
    /// The stream asked for is not a video with a size.
    #[error("the file has no video stream {0} with a size")]
    NoVideo(usize),
    /// The file has no duration to divide.
    #[error("the video has no duration")]
    NoDuration,
    /// The GPU did not take the file and there is no ffmpeg.
    #[error("no GPU or ffmpeg to decode the video")]
    NoBackend,
    /// ffmpeg failed.
    #[error(transparent)]
    Ffmpeg(#[from] FrameSampleError),
    /// The thread tiling the sheets stopped (it panicked).
    #[error("the sheets were not finished: {0}")]
    Stopped(String),
    /// A sheet could not be encoded.
    #[error("cannot encode a sheet: {0}")]
    Encode(#[from] ProcessError),
}

/// A set's width and its thumbnails' size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SetSize {
    width: i32,
    size: ThumbnailSize,
}

/// The widths, pictures and points of one file.
#[derive(Debug, Clone)]
struct SamplingPlan {
    /// The sets' widths, distinct.
    widths: Vec<SetSize>,
    points: Vec<SamplePoint>,
    /// Whether the points come from the file's keyframes (without them,
    /// the GPU would decode from the start for each point).
    #[cfg_attr(
        not(feature = "gpu"),
        expect(dead_code, reason = "only the GPU path needs keyframes")
    )]
    has_keyframes: bool,
    start_ticks: i64,
    hdr: bool,
}

/// Makes the sets `request` asks for.
///
/// # Errors
/// The file cannot be probed or decoded, or a sheet encoded.
pub async fn generate(
    request: &TrickplayRequest,
    backends: &TrickplayBackends,
) -> Result<Vec<GeneratedSet>, TrickplayError> {
    let path = request.path.clone();
    let probe = tokio::task::spawn_blocking(move || jf_probe::probe_file(&path))
        .await
        .map_err(|error| TrickplayError::Probe(error.to_string()))?
        .map_err(|error| TrickplayError::Probe(error.to_string()))?;
    let plan = plan(&probe, request)?;
    #[cfg(feature = "gpu")]
    if let Some(gpu) = backends.gpu.as_ref().filter(|_| plan.has_keyframes) {
        match on_gpu(request, &probe, &plan, Arc::clone(gpu), backends).await {
            Ok(sets) => return Ok(sets),
            Err(error) => {
                tracing::info!(path = %request.path.display(), %error, "trickplay falls back to ffmpeg");
            }
        }
    }
    let Some(ffmpeg) = &backends.ffmpeg else {
        return Err(TrickplayError::NoBackend);
    };
    let sampler = FfmpegFrameSampler {
        ffmpeg: ffmpeg.clone(),
        file: request.path.clone(),
        stream: request.stream,
        start_ticks: plan.start_ticks,
        prefilter: (plan.hdr && backends.tonemapx).then(|| backends.tone_mapping.tonemapx_filter()),
    };
    let sizes: Vec<ThumbnailSize> = plan.widths.iter().map(|set| set.size).collect();
    // Tiling and encoding happen on a blocking thread, the pictures
    // handed over as ffmpeg makes them.
    let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel::<SampledPoint>();
    let filling_plan = plan.clone();
    let layout = request.layout;
    let filled = tokio::task::spawn_blocking(move || {
        let mut filling = Filling::new(&filling_plan, layout);
        while let Some(point) = receiver.blocking_recv() {
            filling.push(point);
        }
        filling.finish(&filling_plan)
    });
    let sampled = sampler
        .sample(&plan.points, &sizes, |point| {
            // The receiver lives until the sender is dropped.
            let _ = sender.send(point);
        })
        .await;
    drop(sender);
    let sets = filled
        .await
        .map_err(|error| TrickplayError::Stopped(error.to_string()))?;
    sampled?;
    sets
}

/// Samples on the GPU (blocking, on its own thread).
#[cfg(feature = "gpu")]
async fn on_gpu(
    request: &TrickplayRequest,
    probe: &ProbeResult,
    plan: &SamplingPlan,
    gpu: Arc<SharedGpu>,
    backends: &TrickplayBackends,
) -> Result<Vec<GeneratedSet>, String> {
    use jf_gpu::ToneMapAlgorithm;

    use crate::gpu_frame_sampler::GpuFrameSampler;

    let path = request.path.clone();
    let probe = probe.clone();
    let plan = plan.clone();
    let stream = request.stream;
    let layout = request.layout;
    let tone_mapping = backends
        .tone_mapping
        .algorithm
        .parse::<ToneMapAlgorithm>()
        .unwrap_or_default();
    tokio::task::spawn_blocking(move || {
        let device = gpu.device().map_err(|error| error.to_string())?;
        let mut sampler = GpuFrameSampler::open(&path, &probe, stream, tone_mapping)
            .map_err(|error| error.to_string())?;
        let sizes: Vec<ThumbnailSize> = plan.widths.iter().map(|set| set.size).collect();
        let mut filling = Filling::new(&plan, layout);
        sampler
            .sample(device, &plan.points, &sizes, |point| filling.push(point))
            .map_err(|error| error.to_string())?;
        filling.finish(&plan).map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Every width's sheets being filled.
struct Filling {
    sheets: Vec<TrickplaySheets>,
    /// The first error placing a picture; later pictures are dropped.
    failed: Option<ProcessError>,
}

impl Filling {
    fn new(plan: &SamplingPlan, layout: SheetLayout) -> Self {
        Self {
            sheets: plan
                .widths
                .iter()
                .map(|set| TrickplaySheets::new(set.size, layout))
                .collect(),
            failed: None,
        }
    }

    /// Places a point's pictures, one per width (a width without one
    /// gets the point's neighbour, as a point without a picture).
    fn push(&mut self, point: SampledPoint) {
        if self.failed.is_some() {
            return;
        }
        for (sheets, frame) in self.sheets.iter_mut().zip(point.frames) {
            if let Err(error) = sheets.push(point.position, frame.pixels) {
                self.failed = Some(error);
                return;
            }
        }
    }

    fn finish(self, plan: &SamplingPlan) -> Result<Vec<GeneratedSet>, TrickplayError> {
        if let Some(error) = self.failed {
            return Err(error.into());
        }
        let mut sets = Vec::new();
        for (set, sheets) in plan.widths.iter().zip(self.sheets) {
            if let Some(sheets) = sheets.finish()? {
                sets.push(GeneratedSet {
                    width: set.width,
                    size: set.size,
                    sheets,
                });
            }
        }
        Ok(sets)
    }
}

/// The widths and points for `request`'s stream of `probe`.
fn plan(probe: &ProbeResult, request: &TrickplayRequest) -> Result<SamplingPlan, TrickplayError> {
    let video = probe
        .streams
        .iter()
        .find(|stream| stream.index == request.stream)
        .filter(|stream| stream.width.is_some_and(|width| width > 0))
        .filter(|stream| stream.height.is_some_and(|height| height > 0))
        .ok_or(TrickplayError::NoVideo(request.stream))?;
    let duration = match &probe.keyframes {
        Some(keyframes) => keyframes.total_duration_ticks,
        None => seconds_ticks(probe.format.duration.as_deref()).unwrap_or(0),
    };
    if duration <= 0 {
        return Err(TrickplayError::NoDuration);
    }
    let windows = sample_point::windows(duration, request.layout.interval);
    let keyframes = probe
        .keyframes
        .as_ref()
        .map(|keyframes| keyframes.keyframe_ticks.as_slice())
        .unwrap_or_default();
    Ok(SamplingPlan {
        widths: set_widths(video, &request.widths),
        points: sample_point::sample_points(&windows, keyframes),
        has_keyframes: !keyframes.is_empty(),
        start_ticks: ffmpeg_frame_sampler::start_ticks(probe),
        hdr: matches!(
            video.color_transfer.as_deref(),
            Some("smpte2084" | "arib-std-b67")
        ),
    })
}

/// Each configured width as Jellyfin makes it (`2 * (width / 2)`, or the
/// video's even width when narrower), once, with its thumbnail size:
/// that width and the height keeping the picture's display aspect, even.
fn set_widths(video: &StreamInfo, widths: &[i32]) -> Vec<SetSize> {
    let coded_width = video.width.unwrap_or(0);
    let height = video.height.unwrap_or(0);
    let display_width = display_width(coded_width, video.sample_aspect_ratio.as_deref());
    let mut sets: Vec<SetSize> = Vec::new();
    for &wanted in widths {
        let set = set_width(wanted, coded_width);
        if sets.iter().any(|known| known.width == set) {
            continue;
        }
        let width = set.unsigned_abs();
        let exact = u64::from(width) * u64::from(height) / u64::from(display_width.max(1));
        let size = ThumbnailSize {
            width,
            height: u32::try_from(exact / 2 * 2).unwrap_or(u32::MAX).max(2),
        };
        sets.push(SetSize { width: set, size });
    }
    sets
}

/// A set's width for the configured `wanted` width of a video
/// `video_width` wide: `2 * (wanted / 2)`, or the video's even width when
/// it is narrower; at least 2.
#[must_use]
pub fn set_width(wanted: i32, video_width: u32) -> i32 {
    let wanted = u32::try_from(wanted).unwrap_or(0);
    let width = (wanted.min(video_width) / 2 * 2).max(2);
    i32::try_from(width).unwrap_or(i32::MAX)
}

/// A coded width stretched by a sample aspect ratio (`num:den`).
fn display_width(coded_width: u32, sample_aspect_ratio: Option<&str>) -> u32 {
    let ratio = sample_aspect_ratio.and_then(|text| {
        let (numerator, denominator) = text.split_once(':')?;
        let numerator: u64 = numerator.parse().ok()?;
        let denominator: u64 = denominator.parse().ok()?;
        (numerator > 0 && denominator > 0).then_some((numerator, denominator))
    });
    match ratio {
        Some((numerator, denominator)) => {
            u32::try_from(u64::from(coded_width) * numerator / denominator).unwrap_or(u32::MAX)
        }
        None => coded_width,
    }
}

/// Seconds as ffprobe writes them, in ticks.
fn seconds_ticks(text: Option<&str>) -> Option<i64> {
    let seconds: f64 = text?.parse().ok()?;
    #[expect(clippy::cast_possible_truncation, reason = "a duration in ticks fits")]
    let ticks = (seconds * TICKS_PER_SECOND).round() as i64;
    Some(ticks)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn video(width: u32, height: u32, sample_aspect_ratio: &str) -> StreamInfo {
        StreamInfo {
            width: Some(width),
            height: Some(height),
            sample_aspect_ratio: Some(sample_aspect_ratio.to_owned()),
            ..StreamInfo::default()
        }
    }

    #[test]
    fn widths_follow_jellyfin() {
        let size = |width, height| ThumbnailSize { width, height };
        let set = |width, size| SetSize { width, size };
        assert_eq!(
            set_widths(&video(1920, 1080, "1:1"), &[320, 321, 640]),
            [set(320, size(320, 180)), set(640, size(640, 360))]
        );
        // Narrower than asked: the video's even width.
        assert_eq!(
            set_widths(&video(255, 192, "1:1"), &[320]),
            [set(254, size(254, 190))]
        );
        // Anamorphic DVD: 720x480 shown 853 wide.
        assert_eq!(
            set_widths(&video(720, 480, "32:27"), &[320]),
            [set(320, size(320, 180))]
        );
    }

    #[test]
    fn durations_read_as_ticks() {
        assert_eq!(seconds_ticks(Some("180.013000")), Some(1_800_130_000));
        assert_eq!(seconds_ticks(None), None);
    }
}
