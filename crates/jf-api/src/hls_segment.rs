//! `GetHlsVideoSegment`: segment `n` of a remux (`-1` the fMP4 init
//! segment), cut and packaged on request by the playback's open
//! `RemuxSource` (`HlsJobs`). Jellyfin starts ffmpeg and waits for its
//! files; a remux needs no process.

use std::path::Path;
use std::time::Instant;

use axum::http::StatusCode;
use axum::response::Response;
use chrono::DateTime;
use chrono::Utc;
use jf_core::mime_types;
use jf_media::EncodingJob;
use jf_media::HlsVariant;
use jf_media::RemuxError;
use jf_media::RemuxSource;
use jf_media::SegmentPlan;
use jf_media::media_backend::BackendKind;

use crate::ApiError;
use crate::HlsCall;
use crate::api_route;
use crate::encoding_query::HlsAction;
use crate::file_response;
use crate::hls_jobs::HlsJobKey;
use crate::hls_jobs::OpenRemux;
use crate::hls_jobs::RemuxSlot;
use crate::hls_transcode;
use crate::hls_transcode::SegmentRequest;
use crate::legacy_params::RequestKind;
use crate::stream_request;
use crate::stream_routes;

/// The init segment's number.
const INIT_SEGMENT: i32 = -1;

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
    let keyframes = state
        .database
        .items()
        .keyframes_of(job.request.item_id)
        .await?;
    let variant = HlsVariant {
        job: &job,
        keyframes: keyframes.as_ref(),
        user_agent: call.user_agent(),
    };
    if backend == BackendKind::Ffmpeg {
        let request = SegmentRequest {
            segment_id: name.segment_id,
            segment_length: variant.segment_length_seconds(),
            extension: if variant.is_fmp4() { ".mp4" } else { ".ts" }.to_owned(),
        };
        return hls_transcode::segment(call, job, request).await;
    }
    let plan = variant
        .plan()
        .ok_or(ApiError::Exception(StatusCode::INTERNAL_SERVER_ERROR))?;
    let fmp4 = variant.is_fmp4();
    let extension = if fmp4 { ".mp4" } else { ".ts" };
    let key = job_key(&job, extension, &variant);
    let modified = source_modified(&job).await;
    let slot = state.hls_jobs.slot(&key, Instant::now());
    let made =
        tokio::task::spawn_blocking(move || make_segment(&slot, &job, plan, name.segment_id, fmp4))
            .await
            .map_err(|error| ApiError::Internal(error.to_string()))?;
    let bytes = match made {
        Ok(bytes) => bytes,
        Err(SegmentFailure::Missing) => return Err(ApiError::Exception(StatusCode::NOT_FOUND)),
        Err(SegmentFailure::Broken(reason)) => {
            state.hls_jobs.remove(&key);
            tracing::warn!("an HLS segment could not be made: {reason}");
            return Err(ApiError::Exception(StatusCode::INTERNAL_SERVER_ERROR));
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
        segment_extension: extension.to_owned(),
        video_stream: job.video_stream.as_ref().map(|stream| stream.index),
        audio_stream: job.audio_stream.as_ref().map(|stream| stream.index),
        segment_length_ms: variant.main_playlist("").desired_segment_length_ms,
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

/// Why no segment came out.
#[derive(Debug)]
enum SegmentFailure {
    /// Not in the playlist (Jellyfin: no such file, 404).
    Missing,
    /// The source cannot be packaged; the playback is dropped.
    Broken(String),
}

/// Segment `segment_id` of the playback in `slot`, opening its source on
/// first use. Runs on a blocking thread.
fn make_segment(
    slot: &RemuxSlot,
    job: &EncodingJob,
    plan: SegmentPlan,
    segment_id: i32,
    fmp4: bool,
) -> Result<Vec<u8>, SegmentFailure> {
    let mut guard = slot
        .lock()
        .map_err(|_| SegmentFailure::Broken("an earlier segment failed".to_owned()))?;
    if guard.is_none() {
        let source = RemuxSource::open_job(job)
            .map_err(|error| SegmentFailure::Broken(error.to_string()))?;
        *guard = Some(OpenRemux { source, plan });
    }
    let Some(open) = guard.as_mut() else {
        return Err(SegmentFailure::Broken("the source did not open".to_owned()));
    };
    if segment_id == INIT_SEGMENT {
        // MPEG-TS has no init segment: Jellyfin finds no such file.
        return if fmp4 {
            Ok(open.source.init_segment())
        } else {
            Err(SegmentFailure::Missing)
        };
    }
    let index = usize::try_from(segment_id).map_err(|_| SegmentFailure::Missing)?;
    let made = if fmp4 {
        open.source.media_segment(&open.plan, index)
    } else {
        open.source.ts_segment(&open.plan, index)
    };
    made.map_err(|error| match error {
        RemuxError::NoSegment(_) => SegmentFailure::Missing,
        other => SegmentFailure::Broken(other.to_string()),
    })
}
