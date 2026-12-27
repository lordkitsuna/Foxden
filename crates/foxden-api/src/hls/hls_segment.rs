//! `GetHlsVideoSegment`: segment `n` (`-1` the fMP4 init segment) of a
//! remux, or of a GPU transcode, cut and packaged on request by the
//! playback's open `RemuxSource` or `GpuTranscode` (`HlsJobs`); ffmpeg
//! jobs go to `hls_transcode`. Jellyfin starts ffmpeg and waits for its
//! files; these need no process.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use std::time::Instant;

use axum::http::StatusCode;
use axum::response::Response;
use chrono::DateTime;
use chrono::Utc;
use foxden_core::mime_types;
use foxden_core::ticks;
use foxden_media::EncodingJob;
use foxden_media::HlsVariant;
use foxden_media::RemuxError;
use foxden_media::RemuxSource;
use foxden_media::SegmentPlan;
use foxden_media::audio_arguments::AudioEncodingSettings;
#[cfg(feature = "gpu")]
use foxden_media::gpu_segment_lanes::GpuSegmentLanes;
#[cfg(feature = "gpu")]
use foxden_media::gpu_segment_lanes::LaneSettings;
#[cfg(feature = "gpu")]
use foxden_media::gpu_segment_lanes::SharedDevice;
use foxden_media::media_backend::BackendKind;
#[cfg(feature = "gpu")]
use foxden_media::video_encoding_settings::ToneMapping;

use crate::ApiError;
use crate::AppState;
use crate::HlsCall;
use crate::config::encoding_settings::EncodingSettings;
use crate::hls::gpu_fallbacks::GpuOutcome;
use crate::hls::hls_jobs::HlsJobKey;
use crate::hls::hls_jobs::OpenPlayback;
use crate::hls::hls_jobs::PlaybackSlot;
use crate::hls::hls_jobs::SegmentSource;
use crate::hls::hls_jobs::VideoOutput;
use crate::hls::hls_transcode;
use crate::hls::hls_transcode::SegmentRequest;
use crate::http::api_route;
use crate::http::file_response;
use crate::playback::encoding_query::HlsAction;
use crate::playback::legacy_params::RequestKind;
use crate::playback::stream_limit;
use crate::playback::stream_request;
use crate::playback::stream_routes;
use crate::playback::transcode_summaries::ServedRequest;
use crate::subtitles::burn_in_files;

/// The init segment's number.
const INIT_SEGMENT: i32 = -1;
/// How long a GPU playback that did not open waits before its one retry.
const GPU_RETRY_DELAY: Duration = Duration::from_millis(500);

/// The route's `{segmentId}.{container}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SegmentName {
    segment_id: i32,
}

/// `GetHlsVideoSegment`.
pub async fn video_segment(call: HlsCall) -> Result<Response, ApiError> {
    segment(&call, RequestKind::Video).await
}

/// `GetHlsAudioSegment`.
pub async fn audio_segment(call: HlsCall) -> Result<Response, ApiError> {
    segment(&call, RequestKind::Audio).await
}

/// `GetDynamicSegment`: made natively for a remux, else by ffmpeg.
async fn segment(call: &HlsCall, kind: RequestKind) -> Result<Response, ApiError> {
    let name = segment_name(call.route_value("segmentId.container"))?;
    let job = call.job(kind, HlsAction::Segment).await?;
    if job.request.start_time_ticks.unwrap_or(0) > 0 {
        // "StartTimeTicks is not allowed.": an ArgumentException.
        return Err(ApiError::Exception(StatusCode::BAD_REQUEST));
    }
    let backend = stream_routes::choose_backend(&call.state, &job)?;
    let state = &call.state;
    // The stored keyframes shape only the segment plan, which only a
    // playback's first segment needs (`plan_for`).
    let variant = HlsVariant {
        job: &job,
        keyframes: None,
        user_agent: call.user_agent(),
    };
    let fmp4 = variant.is_fmp4();
    let extension = if fmp4 { ".mp4" } else { ".ts" };
    let key = job_key(&job, extension, &variant);
    let fallbacks = &state.media.gpu_fallbacks;
    let backend = match backend {
        BackendKind::Gpu
            if fallbacks.outcome(&key, Instant::now()) == Some(GpuOutcome::FellBack) =>
        {
            BackendKind::Ffmpeg
        }
        chosen => chosen,
    };
    let request = SegmentRequest {
        segment_id: name.segment_id,
        segment_length: variant.segment_length_seconds(),
        extension: extension.to_owned(),
    };
    if backend == BackendKind::Ffmpeg {
        return Box::pin(hls_transcode::segment(call, job, request)).await;
    }
    let modified = source_modified(&job).await;
    let reservation = stream_limit::check(state, &job.request)?;
    let segment_ticks = i64::from(variant.segment_length_seconds()) * ticks::PER_SECOND;
    state.media.transcode_summaries.record(&ServedRequest {
        job: &job,
        backend,
        container: if fmp4 { "mp4" } else { "ts" },
        position_ticks: Some(i64::from(name.segment_id.max(0)) * segment_ticks),
    });
    let slot = state.media.hls_jobs.slot(&key, Instant::now());
    let plan = match plan_for(state, &job, &variant, &slot).await {
        Ok(plan) => plan,
        Err(error) => {
            state.media.hls_jobs.remove(&key, &slot);
            return Err(error);
        }
    };
    // ffmpeg finds a burnt-in subtitle's file itself.
    let unprepared = (backend == BackendKind::Gpu).then(|| job.clone());
    let job = match with_subtitle_file(state, job, backend, &slot).await {
        Ok(job) => job,
        Err(error) => {
            // Not left behind empty: it would count against the stream
            // limit and as the play session's job until it idled out.
            if slot.try_lock().is_ok_and(|open| open.is_none()) {
                state.media.hls_jobs.remove(&key, &slot);
            }
            return Err(error);
        }
    };
    let maker = SegmentMaker::new(state, backend, job, name.segment_id, fmp4);
    let worker_slot = Arc::clone(&slot);
    let made = tokio::task::spawn_blocking(move || maker.make(&worker_slot, plan))
        .await
        // A panic poisons the slot: drop the playback with it, so the
        // next request opens it again rather than failing on the lock.
        .unwrap_or_else(|error| Err(SegmentFailure::Broken(error.to_string())));
    if backend == BackendKind::Gpu && !matches!(made, Err(SegmentFailure::GpuUnavailable(_))) {
        fallbacks.record(&key, GpuOutcome::Opened, Instant::now());
    }
    let made = match made {
        Ok(made) => made.finish().await,
        Err(failure) => Err(failure),
    };
    let bytes = match made {
        Ok(bytes) => bytes,
        Err(SegmentFailure::Missing) => return Err(ApiError::Exception(StatusCode::NOT_FOUND)),
        Err(SegmentFailure::Broken(reason)) => {
            state.media.hls_jobs.remove(&key, &slot);
            tracing::warn!("an HLS segment could not be made: {reason}");
            return Err(ApiError::Exception(StatusCode::INTERNAL_SERVER_ERROR));
        }
        Err(SegmentFailure::GpuUnavailable(reason)) => {
            state.media.hls_jobs.remove(&key, &slot);
            let now = Instant::now();
            let untouched = fallbacks.outcome(&key, now).is_none();
            let job = unprepared.filter(|job| untouched && state.backends().ffmpeg_takes(job));
            let Some(job) = job else {
                tracing::warn!("the GPU could not open an HLS playback: {reason}");
                return Err(ApiError::Exception(StatusCode::INTERNAL_SERVER_ERROR));
            };
            tracing::warn!(
                "the GPU could not open an HLS playback twice, ffmpeg makes it: {reason}"
            );
            fallbacks.record(&key, GpuOutcome::FellBack, now);
            drop(reservation);
            return Box::pin(hls_transcode::segment(call, job, request)).await;
        }
    };
    let content_type = mime_types::mime_type_or_octet_stream(&format!("segment{extension}"));
    file_response::memory_file(&call.method, &call.headers, bytes, &content_type, modified)
}

/// The segment id of the route's `{segmentId}.{container}`.
///
/// # Errors
/// No such segment form (404), an id that is not a number or a container
/// outside the pattern (400).
fn segment_name(value: Option<&str>) -> Result<SegmentName, ApiError> {
    let parts = value
        .and_then(api_route::dotted_parameter)
        .ok_or(ApiError::Status(StatusCode::NOT_FOUND))?;
    stream_request::check_container("container", Some(parts.second))?;
    let segment_id = parts.first.trim().parse::<i32>().map_err(|_| {
        let message = format!("The value '{}' is not valid for segmentId.", parts.first);
        ApiError::Validation(vec![("segmentId".to_owned(), vec![message])])
    })?;
    Ok(SegmentName { segment_id })
}

/// The playback a segment request belongs to.
fn job_key(job: &EncodingJob, extension: &str, variant: &HlsVariant<'_>) -> HlsJobKey {
    HlsJobKey {
        item_id: job.request.item_id,
        media_source_id: job.media_source.id.clone(),
        device_id: job.request.device_id.clone(),
        play_session_id: job.request.play_session_id.clone(),
        user_id: job.request.user_id,
        segment_extension: extension.to_owned(),
        video_stream: job.video_stream.as_ref().map(|stream| stream.index),
        audio_stream: job.audio_stream.as_ref().map(|stream| stream.index),
        burnt_subtitle: job
            .burnt_picture_subtitle()
            .or_else(|| job.burnt_text_subtitle())
            .map(|stream| stream.index),
        segment_length_ms: variant.main_playlist("").desired_segment_length_ms,
        video_output: video_output(job),
    }
}

/// What `job` makes of the video, for its playback's key.
fn video_output(job: &EncodingJob) -> VideoOutput {
    if job.copies_video() {
        return VideoOutput::Copy;
    }
    let (width, height) = job.output_size().unwrap_or_default();
    VideoOutput::Transcode {
        codec: job.output_video_codec.clone().unwrap_or_default(),
        width,
        height,
        bitrate: job.output_video_bitrate.unwrap_or_default(),
    }
}

/// The source file's modification time (segments are made from it), now
/// when unknown.
async fn source_modified(job: &EncodingJob) -> DateTime<Utc> {
    let Some(path) = job.media_source.path.as_deref() else {
        return Utc::now();
    };
    match tokio::fs::metadata(Path::new(path))
        .await
        .and_then(|metadata| metadata.modified())
    {
        Ok(modified) => DateTime::<Utc>::from(modified),
        Err(_) => Utc::now(),
    }
}

/// What a segment request's blocking part leaves.
enum Made {
    Bytes(Vec<u8>),
    /// A GPU playback's segment, made by its lanes.
    #[cfg(feature = "gpu")]
    Gpu {
        lanes: Arc<GpuSegmentLanes>,
        index: usize,
    },
}

impl Made {
    /// The segment's bytes, waiting for the lanes when they make it.
    async fn finish(self) -> Result<Vec<u8>, SegmentFailure> {
        match self {
            Self::Bytes(bytes) => Ok(bytes),
            #[cfg(feature = "gpu")]
            Self::Gpu { lanes, index } => lanes.segment(index).await.map_err(SegmentFailure::from),
        }
    }
}

/// Why no segment came out.
#[derive(Debug)]
enum SegmentFailure {
    /// Not in the playlist (Jellyfin: no such file, 404).
    Missing,
    /// The source cannot be packaged; the playback is dropped.
    Broken(String),
    /// The GPU failed twice to open the playback: ffmpeg may make it.
    GpuUnavailable(String),
}

impl From<RemuxError> for SegmentFailure {
    fn from(error: RemuxError) -> Self {
        match error {
            RemuxError::NoSegment(_) => Self::Missing,
            other => Self::Broken(other.to_string()),
        }
    }
}

/// How GPU transcodes tone map HDR sources: the `Tonemapping*` options.
#[cfg(feature = "gpu")]
fn tone_mapping(state: &AppState) -> ToneMapping {
    EncodingSettings::read(&state.config)
        .transcode()
        .video
        .tone_mapping
}

/// `job` with its burnt-in text subtitle's file found, when a GPU
/// transcode is about to open in `slot` (the ffmpeg path finds it before
/// each start).
async fn with_subtitle_file(
    state: &AppState,
    job: EncodingJob,
    backend: BackendKind,
    slot: &PlaybackSlot,
) -> Result<EncodingJob, ApiError> {
    if backend != BackendKind::Gpu || job.burnt_text_subtitle().is_none() || is_open(slot) {
        return Ok(job);
    }
    let prepared = Box::pin(burn_in_files::prepare(state, &job)).await?;
    Ok(prepared.map_or(job, |prepared| *prepared))
}

/// Whether `slot` is seen holding an open playback, without waiting: a
/// segment being made holds it for as long as that takes, so a busy
/// slot counts as not open yet (the caller then prepares what an
/// opening needs, which does no harm when it is open after all).
fn is_open(slot: &PlaybackSlot) -> bool {
    slot.try_lock().is_ok_and(|open| open.is_some())
}

/// The segment plan the playback in `slot` opens with, from the source's
/// stored keyframes; `None` when it is open already (its plan is kept
/// with it), so later segments need not load them.
///
/// # Errors
/// The keyframes cannot be loaded, or the source has no segment length
/// or runtime to plan by (500).
async fn plan_for(
    state: &AppState,
    job: &EncodingJob,
    variant: &HlsVariant<'_>,
    slot: &PlaybackSlot,
) -> Result<Option<SegmentPlan>, ApiError> {
    if is_open(slot) {
        return Ok(None);
    }
    let keyframes = state
        .database
        .items()
        .keyframes_of(job.source_item_id())
        .await?;
    let variant = HlsVariant {
        keyframes: keyframes.as_ref(),
        ..*variant
    };
    let plan = variant
        .plan()
        .ok_or(ApiError::Exception(StatusCode::INTERNAL_SERVER_ERROR))?;
    Ok(Some(plan))
}

/// One segment request's work, done on a blocking thread.
struct SegmentMaker {
    backend: BackendKind,
    job: EncodingJob,
    segment_id: i32,
    fmp4: bool,
    #[cfg(feature = "gpu")]
    gpu: SharedDevice,
    /// How GPU transcodes tone map HDR sources.
    #[cfg(feature = "gpu")]
    tone_mapping: ToneMapping,
    /// How transcoded audio is mixed down.
    audio: AudioEncodingSettings,
}

impl SegmentMaker {
    fn new(
        state: &AppState,
        backend: BackendKind,
        job: EncodingJob,
        segment_id: i32,
        fmp4: bool,
    ) -> Self {
        Self {
            backend,
            job,
            segment_id,
            fmp4,
            #[cfg(feature = "gpu")]
            gpu: SharedDevice {
                gpu: Arc::clone(&state.media.gpu_device),
                playbacks: Arc::clone(&state.media.gpu_playbacks),
            },
            #[cfg(feature = "gpu")]
            tone_mapping: tone_mapping(state),
            audio: EncodingSettings::read(&state.config).transcode().audio,
        }
    }

    /// Segment `segment_id` of the playback in `slot`, opening its
    /// source (cut by `plan`, given whenever the slot was not seen open)
    /// on first use: a remux's made here, a GPU playback's left to its
    /// lanes.
    fn make(self, slot: &PlaybackSlot, plan: Option<SegmentPlan>) -> Result<Made, SegmentFailure> {
        let mut guard = slot
            .lock()
            .map_err(|_| SegmentFailure::Broken("an earlier segment failed".to_owned()))?;
        if guard.is_none() {
            // A slot seen open stays open: only a request that saw it
            // empty (or busy) comes without a plan.
            let plan = plan.ok_or_else(|| {
                SegmentFailure::Broken("the playback has no segment plan".to_owned())
            })?;
            let source = self.open_once_more(&plan)?;
            *guard = Some(OpenPlayback { source, plan });
        }
        let Some(open) = guard.as_mut() else {
            return Err(SegmentFailure::Broken("the source did not open".to_owned()));
        };
        if self.segment_id == INIT_SEGMENT {
            // MPEG-TS has no init segment: Jellyfin finds no such file.
            return if self.fmp4 {
                Ok(Made::Bytes(open.source.init_segment()))
            } else {
                Err(SegmentFailure::Missing)
            };
        }
        let index = usize::try_from(self.segment_id).map_err(|_| SegmentFailure::Missing)?;
        match &mut open.source {
            SegmentSource::Remux(remux) => {
                let made = if self.fmp4 {
                    remux.media_segment(&open.plan, index)
                } else {
                    remux.ts_segment(&open.plan, index)
                };
                Ok(Made::Bytes(made?))
            }
            #[cfg(feature = "gpu")]
            SegmentSource::Gpu(lanes) => Ok(Made::Gpu {
                lanes: Arc::clone(lanes),
                index,
            }),
        }
    }

    /// The source of the backend chosen; a GPU playback that does not
    /// open is tried once more after a moment (the device or an encode
    /// session may be busy), and then left to ffmpeg.
    fn open_once_more(&self, plan: &SegmentPlan) -> Result<SegmentSource, SegmentFailure> {
        let first = match self.open(plan) {
            Ok(source) => return Ok(source),
            Err(error) => error,
        };
        if self.backend != BackendKind::Gpu {
            return Err(SegmentFailure::Broken(first.to_string()));
        }
        tracing::info!("the GPU could not open an HLS playback, trying once more: {first}");
        std::thread::sleep(GPU_RETRY_DELAY);
        self.open(plan)
            .map_err(|error| SegmentFailure::GpuUnavailable(error.to_string()))
    }

    /// The source of the backend chosen.
    fn open(
        &self,
        // Only GPU lanes cut by the plan when they open.
        #[cfg_attr(not(feature = "gpu"), expect(unused_variables))] plan: &SegmentPlan,
    ) -> Result<SegmentSource, RemuxError> {
        #[cfg(feature = "gpu")]
        if self.backend == BackendKind::Gpu {
            let settings = LaneSettings {
                job: self.job.clone(),
                tone_mapping: self.tone_mapping,
                audio: self.audio,
                fmp4: self.fmp4,
            };
            return GpuSegmentLanes::open(self.gpu.clone(), settings, plan.clone())
                .map(|lanes| SegmentSource::Gpu(Arc::new(lanes)));
        }
        debug_assert_eq!(
            self.backend,
            BackendKind::NativeRemux,
            "only remuxes and GPU transcodes are made here"
        );
        RemuxSource::open_job(&self.job, &self.audio)
            .map(|remux| SegmentSource::Remux(Box::new(remux)))
    }
}
