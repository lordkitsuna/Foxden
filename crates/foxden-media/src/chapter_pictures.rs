//! `extract`: a video's chapter pictures, one per chapter time, taken as
//! trickplay's thumbnails are (ADR 0062): the window from the time to the
//! next chapter (at most `WINDOW_TICKS`) shows its first keyframe, else
//! the picture shown at the time; at the video's display size, or within
//! the `ChapterImageResolution` box, each encoded as a JPEG as it comes,
//! on the GPU when the server has one and ffmpeg otherwise.

use std::path::PathBuf;
#[cfg(feature = "gpu")]
use std::sync::Arc;

use foxden_images::ImageSize;
use foxden_images::ProcessError;
use foxden_os::background;
use foxden_probe::ProbeResult;

use crate::ffmpeg_frame_sampler;
use crate::ffmpeg_frame_sampler::FfmpegFrameSampler;
use crate::sample_point;
use crate::sample_point::SamplePoint;
use crate::sample_point::SampleWindow;
use crate::sample_point::SampledPoint;
use crate::sample_point::ThumbnailSize;
use crate::sampler_backends;
use crate::sampler_backends::SamplerBackends;
use crate::sampling_error::SamplingError;

/// How far past a chapter's time its picture may be: ten seconds.
const WINDOW_TICKS: i64 = 100_000_000;
/// How many sampled pictures wait for the encoding thread at most.
const PICTURES_IN_FLIGHT: usize = 16;

/// What to take.
#[derive(Debug, Clone)]
pub struct ChapterPictureRequest {
    /// The video file.
    pub path: PathBuf,
    /// The video stream's ffprobe index.
    pub stream: usize,
    /// Each chapter's time to show, in ticks.
    pub times: Vec<i64>,
    /// The JPEG quality.
    pub jpeg_quality: u8,
    /// `ChapterImageResolution`'s box (`None` for `MatchSource`): larger
    /// videos are scaled down into it, keeping their shape (Jellyfin's
    /// `-s` stretches to the box, and enlarges smaller videos).
    pub max_size: Option<ThumbnailSize>,
}

/// The chapters' pictures in a request's order, as JPEGs (`None` where
/// none was decoded).
pub type ChapterPictures = Vec<Option<Vec<u8>>>;

/// Takes the pictures `request` asks for.
///
/// # Errors
/// The file cannot be probed or decoded, or a picture encoded.
pub async fn extract(
    request: &ChapterPictureRequest,
    backends: &SamplerBackends,
) -> Result<ChapterPictures, SamplingError> {
    let probe = sampler_backends::probe(&request.path).await?;
    let plan = plan(&probe, request)?;
    #[cfg(feature = "gpu")]
    if let Some(gpu) = backends.gpu.as_ref().filter(|_| plan.has_keyframes) {
        match on_gpu(request, &probe, &plan, Arc::clone(gpu), backends).await {
            Ok(pictures) => return Ok(pictures),
            Err(error) => {
                tracing::info!(path = %request.path.display(), %error, "chapter pictures fall back to ffmpeg");
            }
        }
    }
    let Some(ffmpeg) = &backends.ffmpeg else {
        return Err(SamplingError::NoBackend);
    };
    let sampler = FfmpegFrameSampler {
        ffmpeg: ffmpeg.clone(),
        file: request.path.clone(),
        stream: request.stream,
        start_ticks: ffmpeg_frame_sampler::start_ticks(&probe),
        prefilter: (plan.hdr && backends.tonemapx).then(|| backends.tone_mapping.tonemapx_filter()),
    };
    // Encoding happens on a blocking thread, the pictures handed over as
    // ffmpeg makes them; while that thread (at background priority) is
    // behind, the sends wait and ffmpeg with them.
    let (sender, mut receiver) = tokio::sync::mpsc::channel::<SampledPoint>(PICTURES_IN_FLIGHT);
    let encoding_plan = plan.clone();
    let quality = request.jpeg_quality;
    let encoded = background::spawn_blocking(move || {
        let mut pictures = Pictures::new(&encoding_plan, quality);
        while let Some(point) = receiver.blocking_recv() {
            pictures.push(point);
        }
        pictures.finish()
    });
    let sending = &sender;
    let sampled = sampler
        .sample_awaiting(&plan.points, &[plan.size], move |point| async move {
            // The receiver lives until the sender is dropped (or the
            // encoding thread stopped, whose error then comes below).
            let _ = sending.send(point).await;
        })
        .await;
    drop(sender);
    let pictures = encoded
        .await
        .map_err(|error| SamplingError::Stopped(error.to_string()))?;
    sampled?;
    pictures
}

/// Samples on the GPU (blocking, on its own thread).
#[cfg(feature = "gpu")]
async fn on_gpu(
    request: &ChapterPictureRequest,
    probe: &ProbeResult,
    plan: &PicturePlan,
    gpu: Arc<crate::shared_gpu::SharedGpu>,
    backends: &SamplerBackends,
) -> Result<ChapterPictures, String> {
    use foxden_gpu::ToneMapAlgorithm;

    use crate::gpu_frame_sampler::GpuFrameSampler;

    let path = request.path.clone();
    let probe = probe.clone();
    let plan = plan.clone();
    let stream = request.stream;
    let quality = request.jpeg_quality;
    let tone_mapping = backends
        .tone_mapping
        .algorithm
        .parse::<ToneMapAlgorithm>()
        .unwrap_or_default();
    background::spawn_blocking(move || {
        let device = gpu.device().map_err(|error| error.to_string())?;
        let mut sampler = GpuFrameSampler::open(&path, &probe, stream, tone_mapping)
            .map_err(|error| error.to_string())?;
        let mut pictures = Pictures::new(&plan, quality);
        sampler
            .sample(&device, &plan.points, &[plan.size], |point| {
                pictures.push(point);
            })
            .map_err(|error| error.to_string())?;
        pictures.finish().map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())?
}

/// The size and points of one file's pictures.
#[derive(Debug, Clone)]
struct PicturePlan {
    size: ThumbnailSize,
    /// In time order.
    points: Vec<SamplePoint>,
    /// The request's position of each point.
    positions: Vec<usize>,
    /// Whether the points come from the file's keyframes.
    #[cfg_attr(
        not(feature = "gpu"),
        expect(dead_code, reason = "only the GPU path needs keyframes")
    )]
    has_keyframes: bool,
    hdr: bool,
}

/// The pictures being encoded.
struct Pictures {
    size: ThumbnailSize,
    positions: Vec<usize>,
    quality: u8,
    encoded: ChapterPictures,
    /// The first error encoding a picture; later pictures are dropped.
    failed: Option<ProcessError>,
}

impl Pictures {
    fn new(plan: &PicturePlan, quality: u8) -> Self {
        Self {
            size: plan.size,
            positions: plan.positions.clone(),
            quality,
            encoded: vec![None; plan.positions.len()],
            failed: None,
        }
    }

    /// Encodes a point's picture (a picture of another size is dropped).
    fn push(&mut self, point: SampledPoint) {
        if self.failed.is_some() {
            return;
        }
        let Some(frame) = point.frames.into_iter().next() else {
            return;
        };
        let Some(&position) = self.positions.get(point.position) else {
            return;
        };
        if frame.width != self.size.width || frame.height != self.size.height {
            return;
        }
        let size = ImageSize {
            width: frame.width,
            height: frame.height,
        };
        match foxden_images::rgb_jpeg::encode(size, &frame.pixels, self.quality) {
            Ok(jpeg) => self.encoded[position] = Some(jpeg),
            Err(error) => self.failed = Some(error),
        }
    }

    fn finish(self) -> Result<ChapterPictures, SamplingError> {
        match self.failed {
            Some(error) => Err(error.into()),
            None => Ok(self.encoded),
        }
    }
}

/// The size and points for `request`'s stream of `probe`.
fn plan(
    probe: &ProbeResult,
    request: &ChapterPictureRequest,
) -> Result<PicturePlan, SamplingError> {
    let video = probe
        .streams
        .iter()
        .find(|stream| stream.index == request.stream)
        .filter(|stream| stream.width.is_some_and(|width| width > 0))
        .filter(|stream| stream.height.is_some_and(|height| height > 0))
        .ok_or(SamplingError::NoVideo(request.stream))?;
    let duration = match &probe.keyframes {
        Some(keyframes) => keyframes.total_duration_ticks,
        None => sampler_backends::seconds_ticks(probe.format.duration.as_deref()).unwrap_or(0),
    };
    let display_width = sampler_backends::display_width(
        video.width.unwrap_or(0),
        video.sample_aspect_ratio.as_deref(),
    );
    // `scale=round(iw*sar/2)*2:round(ih/2)*2`.
    let display = ThumbnailSize {
        width: (display_width.div_ceil(2) * 2).max(2),
        height: (video.height.unwrap_or(0).div_ceil(2) * 2).max(2),
    };
    // Coded sizes come from the file too.
    let largest = ThumbnailSize {
        width: sampler_backends::MAX_PICTURE_SIDE,
        height: sampler_backends::MAX_PICTURE_SIDE,
    };
    let display = fit_within(display, largest);
    let size = request
        .max_size
        .map_or(display, |bounds| fit_within(display, bounds));
    let mut positions: Vec<usize> = (0..request.times.len()).collect();
    positions.sort_by_key(|&position| request.times[position]);
    let windows = windows(&request.times, &positions, duration);
    let keyframes = probe
        .keyframes
        .as_ref()
        .map(|keyframes| keyframes.keyframe_ticks.as_slice())
        .unwrap_or_default();
    Ok(PicturePlan {
        size,
        points: sample_point::sample_points(&windows, keyframes),
        positions,
        has_keyframes: !keyframes.is_empty(),
        hdr: sampler_backends::is_hdr(video),
    })
}

/// `size` scaled down to fit `bounds` keeping its shape (as is when it
/// fits), in even pixels of at least 2.
fn fit_within(size: ThumbnailSize, bounds: ThumbnailSize) -> ThumbnailSize {
    if size.width <= bounds.width && size.height <= bounds.height {
        return size;
    }
    let scale = (f64::from(bounds.width) / f64::from(size.width))
        .min(f64::from(bounds.height) / f64::from(size.height));
    let even = |pixels: u32| {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a scale below 1 of a u32 is a small positive number"
        )]
        let half = (f64::from(pixels) * scale / 2.0).round() as u32;
        (half * 2).max(2)
    };
    ThumbnailSize {
        width: even(size.width),
        height: even(size.height),
    }
}

/// Each time's window, in time order (`order`): up to the next later time
/// or `WINDOW_TICKS` past it, within the video's `duration` (when known),
/// at least a tick.
fn windows(times: &[i64], order: &[usize], duration: i64) -> Vec<SampleWindow> {
    let mut windows = Vec::with_capacity(order.len());
    for (rank, &position) in order.iter().enumerate() {
        let start = times[position];
        let mut end = start + WINDOW_TICKS;
        if let Some(next) = order[rank + 1..]
            .iter()
            .map(|&later| times[later])
            .find(|&later| later > start)
        {
            end = end.min(next);
        }
        if duration > start {
            end = end.min(duration);
        }
        windows.push(SampleWindow {
            start,
            end: end.max(start + 1),
        });
    }
    windows
}

#[cfg(test)]
mod tests {
    use foxden_probe::StreamInfo;

    use super::*;

    #[test]
    fn windows_end_at_the_next_chapter() {
        let second = 10_000_000;
        // Out of order, a repeated time, the last past the duration.
        let times = [60 * second, 0, 63 * second, 60 * second, 200 * second];
        let mut order: Vec<usize> = (0..times.len()).collect();
        order.sort_by_key(|&position| times[position]);
        let windows = windows(&times, &order, 100 * second);
        let spans: Vec<(i64, i64)> = windows
            .iter()
            .map(|window| (window.start / second, window.end / second))
            .collect();
        assert_eq!(spans, [(0, 10), (60, 63), (60, 63), (63, 73), (200, 210)]);
    }

    #[test]
    fn pictures_fit_the_resolution_box() {
        let size = |width, height| ThumbnailSize { width, height };
        let box_720 = size(1280, 720);
        assert_eq!(
            fit_within(size(3840, 1606), box_720),
            size(1280, 536),
            "wide film"
        );
        assert_eq!(fit_within(size(1440, 1080), box_720), size(960, 720), "4:3");
        assert_eq!(
            fit_within(size(854, 480), box_720),
            size(854, 480),
            "never enlarged"
        );
    }

    #[test]
    fn a_crafted_aspect_ratio_gives_no_giant_picture() {
        let probe = ProbeResult {
            streams: vec![StreamInfo {
                index: 0,
                width: Some(1920),
                height: Some(1080),
                sample_aspect_ratio: Some("2147483647:1".to_owned()),
                ..StreamInfo::default()
            }],
            ..ProbeResult::default()
        };
        let request = ChapterPictureRequest {
            path: PathBuf::from("/media/video.mkv"),
            stream: 0,
            times: vec![0],
            jpeg_quality: 90,
            max_size: None,
        };
        let size = plan(&probe, &request).expect("a plan").size;
        assert!(
            size.width <= sampler_backends::MAX_PICTURE_SIDE
                && size.height <= sampler_backends::MAX_PICTURE_SIDE,
            "{size:?}"
        );
    }
}
