//! `GetDynamicSegment` through ffmpeg: the playback's output lives at
//! `<transcode folder>/<md5>.m3u8` with segments `<md5><n>.<ext>` beside
//! it; a request for a segment that is neither written nor coming soon
//! (re)starts ffmpeg at that segment, every request waits until its
//! segment is complete, and serving it counts as an active request of the
//! job and moves the download position the throttler and segment cleaner
//! go by.

use std::any::Any;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::http::StatusCode;
use axum::response::Response;
use foxden_core::VideoType;
use foxden_core::mime_types;
use foxden_core::ticks;
use foxden_media::EncodingJob;
use foxden_media::adaptive_presets::PresetChoice;
use foxden_media::command_line::CommandLine;
use foxden_media::command_line::HlsOutput;
use foxden_media::command_line::TranscodeSettings;
use foxden_media::encoder_preset::EncoderPreset;
use foxden_media::encoder_speeds::SpeedLearning;
use foxden_media::ffmpeg_binary::FfmpegBinary;
use foxden_media::ffmpeg_command::FfmpegCommand;
use foxden_media::job_pacing::InputProtocol;
use foxden_media::job_pacing::JobPacing;
use foxden_media::job_pacing::PacedStream;
use foxden_media::job_pacing::StreamInput;
use foxden_media::media_backend::BackendKind;
use foxden_media::media_source::MediaProtocol;
use foxden_media::transcode_manager::JobFiles;
use foxden_media::transcode_manager::JobStart;
use foxden_media::transcode_manager::TranscodeManager;
use foxden_media::transcoding_job::JobIdentity;
use foxden_media::transcoding_job::TranscodingJob;
use foxden_media::transcoding_job::TranscodingJobKind;

use crate::ApiError;
use crate::AppState;
use crate::HlsCall;
use crate::config::encoding_settings::EncodingSettings;
use crate::hls::hls_files::HlsFiles;
use crate::hls::hls_parallel_plan;
use crate::hls::hls_parallel_plan::Group;
use crate::http::file_response;
use crate::http::file_response::ServedFile;
use crate::http::file_response::ServedTypes;
use crate::playback::stream_limit;
use crate::playback::stream_routes;
use crate::playback::transcode_summaries::ServedRequest;
use crate::playback::worker_logs::WorkerLogs;
use crate::subtitles::burn_in_files;

/// How often a request looks for its segment.
const SEGMENT_POLL: Duration = Duration::from_millis(100);
/// Segments ahead of the encoder worth waiting for, in seconds of video
/// (`24 / SegmentLength` segments).
const WAITABLE_SECONDS: i32 = 24;

/// x264 reference frames of encodes whose preset may change during
/// playback: veryfast's own, so every preset from veryfast to medium
/// writes the same parameter sets and a client holding the first ones
/// (an fMP4 header, hls.js) decodes the segments after a change.
const STEPPED_REFERENCE_FRAMES: u32 = 1;

/// One segment request of a transcode.
#[derive(Debug, Clone)]
pub struct SegmentRequest {
    pub segment_id: i32,
    pub segment_length: i32,
    /// `.ts` or `.mp4`.
    pub extension: String,
}

/// `GetDynamicSegment` when the backend chain chose ffmpeg.
///
/// # Errors
/// ffmpeg cannot start (500) or the segment never appears (404).
pub async fn segment(
    call: &HlsCall,
    mut job: EncodingJob,
    request: SegmentRequest,
) -> Result<Response, ApiError> {
    let state = &call.state;
    let ffmpeg = state
        .media
        .ffmpeg
        .clone()
        .ok_or_else(stream_routes::no_transcoder)?;
    let manager = Arc::clone(&state.media.transcodes);
    let output = HlsFiles::of(call, &job, &request.extension);
    let segment_path = output.segment(request.segment_id);
    if tokio::fs::try_exists(&segment_path).await.unwrap_or(false) {
        if let Some(step) = preset_step(call, &output, &request).await {
            let lock = manager.lock(&output.playlist).await;
            let started = change_preset(call, &job, &ffmpeg, &output, &request, &step).await?;
            drop(lock);
            return serve(call, &output, &request, Some(started), &job).await;
        }
        let running = manager.begin_request(&output.playlist, TranscodingJobKind::Hls);
        return serve(call, &output, &request, running, &job).await;
    }
    let _reservation = stream_limit::check(state, &job.request)?;
    let lock = manager.lock(&output.playlist).await;
    if tokio::fs::try_exists(&segment_path).await.unwrap_or(false) {
        let running = manager.begin_request(&output.playlist, TranscodingJobKind::Hls);
        drop(lock);
        return serve(call, &output, &request, running, &job).await;
    }
    let current = output.current_index(&manager).await;
    let gap = WAITABLE_SECONDS / request.segment_length.max(1);
    // A segment-parallel group's worker may already have taken it.
    let taken = manager
        .job_for_path(&output.playlist, TranscodingJobKind::Hls)
        .is_some_and(|running| running.chunk_status(request.segment_id).is_some());
    let restart = match current {
        _ if request.segment_id == -1 => true,
        None => true,
        Some(index) => request.segment_id < index || (!taken && request.segment_id - index > gap),
    };
    let running = if restart {
        let started = restart_at(call, &mut job, &ffmpeg, &output, &request, current).await?;
        Some(started)
    } else {
        let running = manager.begin_request(&output.playlist, TranscodingJobKind::Hls);
        if let Some(running) = &running {
            running.resume_from_throttle().await;
        }
        running
    };
    drop(lock);
    serve(call, &output, &request, running, &job).await
}

/// Stops the playback's jobs (keeping their files), drops the half
/// written last segment, and starts ffmpeg at the requested segment from
/// its start time (`runtimeTicks`).
async fn restart_at(
    call: &HlsCall,
    job: &mut EncodingJob,
    ffmpeg: &FfmpegBinary,
    output: &HlsFiles,
    request: &SegmentRequest,
    current: Option<i32>,
) -> Result<Arc<TranscodingJob>, ApiError> {
    tracing::debug!(
        segment = request.segment_id,
        ?current,
        "starting ffmpeg for an HLS segment"
    );
    let manager = &call.state.media.transcodes;
    let device = job.request.device_id.clone().unwrap_or_default();
    // A group deletes its own unfinished segments when it stops.
    let group = manager
        .job_for_path(&output.playlist, TranscodingJobKind::Hls)
        .is_some_and(|running| running.is_parallel());
    manager
        .kill_jobs(
            &device,
            job.request.play_session_id.as_deref(),
            JobFiles::Keep,
        )
        .await;
    // `current` is the segment one ffmpeg was writing (its last file).
    if let Some(last) = current
        && !group
    {
        let _ = tokio::fs::remove_file(output.segment(last)).await;
    }
    job.request.start_time_ticks = Some(job.request.current_runtime_ticks);
    let at = StartAt {
        segment_length: request.segment_length,
        start_number: request.segment_id.max(0),
        event_playlist: false,
        wait_for: Some(output.segment(request.segment_id)),
        preset: None,
    };
    start(call, job, ffmpeg, output, at).await
}

/// A preset change due during playback.
#[derive(Debug, Clone)]
struct PresetStep {
    choice: PresetChoice,
    from: EncoderPreset,
    /// The segment the encoder is writing, where the new preset starts.
    at: i32,
}

/// The preset change due for the playback's running encode (ADR 0025),
/// judged on a request for a segment it has written or is writing. A
/// slower preset waits for two complete segments ahead of the client; a
/// faster one may redo the segment the client waits for.
async fn preset_step(
    call: &HlsCall,
    output: &HlsFiles,
    request: &SegmentRequest,
) -> Option<PresetStep> {
    let state = &call.state;
    let rule = state.config.transcoding().playback_steps()?;
    let manager = &state.media.transcodes;
    let running = manager.job_for_path(&output.playlist, TranscodingJobKind::Hls)?;
    let encode = running.running_encode()?;
    let others = manager.running_encodes().saturating_sub(1);
    let choice = rule.step(&state.media.encoder_speeds, &encode, others)?;
    // Only a change that is due looks at the files.
    let at = output.current_index(manager).await?;
    let from = encode.key.preset;
    let slower = choice.preset < from;
    let ahead = at - request.segment_id;
    if ahead < 0 || (slower && ahead < 2) {
        return None;
    }
    Some(PresetStep { choice, from, at })
}

/// Restarts the playback's encode at segment `step.at` with the new
/// preset, as a seek restart does: the jobs stop keeping their files and
/// the segments from `step.at` on are dropped.
async fn change_preset(
    call: &HlsCall,
    job: &EncodingJob,
    ffmpeg: &FfmpegBinary,
    output: &HlsFiles,
    request: &SegmentRequest,
    step: &PresetStep,
) -> Result<Arc<TranscodingJob>, ApiError> {
    tracing::info!(
        from = step.from.x26x_name(),
        to = step.choice.preset.x26x_name(),
        segment = step.at,
        reason = %step.choice.reason,
        "changing the encoder preset during playback"
    );
    let device = job.request.device_id.clone().unwrap_or_default();
    call.state
        .media
        .transcodes
        .kill_jobs(
            &device,
            job.request.play_session_id.as_deref(),
            JobFiles::Keep,
        )
        .await;
    // The old job may have gone past `at` before it stopped: a later
    // segment left behind would make `at` look complete too early.
    let mut index = step.at;
    while tokio::fs::remove_file(output.segment(index)).await.is_ok() {
        index += 1;
    }
    // Segments before the last are all of the regular length, and `at`
    // is not before the requested one.
    let mut restarted = job.clone();
    let start_ticks = job.request.current_runtime_ticks.saturating_add(
        i64::from(step.at.saturating_sub(request.segment_id))
            .saturating_mul(job.request.actual_segment_length_ticks),
    );
    restarted.request.start_time_ticks = Some(start_ticks);
    restarted.request.current_runtime_ticks = start_ticks;
    let at = StartAt {
        segment_length: request.segment_length,
        start_number: step.at,
        event_playlist: false,
        wait_for: Some(output.segment(step.at)),
        preset: Some(step.choice.preset),
    };
    start(call, &restarted, ffmpeg, output, at).await
}

/// `job` sent to start one video segment earlier when it reads a
/// rustpiped video through the relay (`RemoteRelay::seek_margin`), so
/// that the video starts at or before the asked position; `None` for
/// any other job.
fn earlier_through_relay(state: &AppState, job: &EncodingJob) -> Option<EncodingJob> {
    let start = job.request.start_time_ticks.filter(|start| *start > 0)?;
    if job.media_source.protocol == MediaProtocol::File {
        return None;
    }
    let address = job.media_source.path.as_deref()?;
    let margin = state.rustpiped.relay.seek_margin(address)?;
    let mut earlier = job.clone();
    earlier.request.start_time_ticks = Some(
        start
            .saturating_sub(ticks::from_seconds(margin.as_secs_f64()))
            .max(0),
    );
    Some(earlier)
}

/// Where and how a job starts.
#[derive(Debug, Clone)]
pub(crate) struct StartAt {
    pub(crate) segment_length: i32,
    pub(crate) start_number: i32,
    pub(crate) event_playlist: bool,
    /// The file to wait for (the playlist when `None`).
    wait_for: Option<PathBuf>,
    /// The preset a change during playback chose.
    preset: Option<EncoderPreset>,
}

/// `StartFfMpeg` writing `output` from segment `at.start_number`.
async fn start(
    call: &HlsCall,
    job: &EncodingJob,
    ffmpeg: &FfmpegBinary,
    output: &HlsFiles,
    at: StartAt,
) -> Result<Arc<TranscodingJob>, ApiError> {
    let state = &call.state;
    let prepared = Box::pin(burn_in_files::prepare(state, job)).await?;
    let job = prepared.as_deref().unwrap_or(job);
    let earlier = earlier_through_relay(state, job);
    let job = earlier.as_ref().unwrap_or(job);
    let mut settings = EncodingSettings::read(&state.config).transcode();
    let group = Group::of(state, job, &at);
    let encoder = plan_encoder(state, job, &at, group, &mut settings);
    let line = CommandLine {
        job,
        settings: &settings,
        ffmpeg_version: &ffmpeg.version,
    };
    let arguments = line.hls(HlsOutput {
        playlist: &output.playlist,
        segment_length: at.segment_length,
        event_playlist: at.event_playlist,
        start_number: i64::from(at.start_number),
    });
    let logs = WorkerLogs::of(state, job);
    let _ = tokio::fs::create_dir_all(&logs.folder).await;
    let log_file = logs.next_file();
    let parallel = group.map(|group| {
        hls_parallel_plan::parallel_plan(group, job, &at, &settings, ffmpeg, output, logs)
    });
    let first = output.segment(at.start_number);
    let seed = (at.wait_for.as_deref() == Some(first.as_path())).then_some(at.start_number);
    let start = JobStart {
        identity: JobIdentity {
            kind: TranscodingJobKind::Hls,
            path: output.playlist.clone(),
            play_session_id: job.request.play_session_id.clone(),
            device_id: job.request.device_id.clone(),
            live_stream_id: job.request.live_stream_id.clone(),
            user_id: job.request.user_id,
            item_id: job.request.item_id,
        },
        command: FfmpegCommand {
            arguments,
            working_directory: None,
            log_file,
            runtime_ticks: job.media_source.run_time_ticks,
            start_ticks: job.request.start_time_ticks,
            confinement: job.confinement(&ffmpeg.ffmpeg, output_folder(&output.playlist)),
        },
        wait_for: at.wait_for,
        settle: Duration::ZERO,
        pacing: JobPacing::for_stream(&paced_stream(job, at.segment_length)),
        learning: encoder.learning,
        playback_steps: encoder.playback_steps,
        parallel,
    };
    let started = state
        .media
        .transcodes
        .start(ffmpeg, start)
        .await
        .map_err(stream_routes::start_error)?;
    // The segment waited for is written: segment requests look for the
    // newer ones from there.
    if let Some(first) = seed {
        started.record_newest_segment(first);
    }
    Ok(started)
}

/// How a job's encoder preset is chosen, learned and changed.
struct EncoderPlan {
    learning: Option<SpeedLearning>,
    playback_steps: Option<EncoderPreset>,
}

/// The preset of a job starting `at` (set in `settings`, ADR 0025):
/// Jellyfin's veryfast (superfast for event playlists), the learned one
/// (for `group`'s workers, or one ffmpeg) or the one a change chose; VOD
/// x264 encodes of one ffmpeg may change it during playback when no
/// preset is configured (x265's parameter sets differ between presets).
fn plan_encoder(
    state: &AppState,
    job: &EncodingJob,
    at: &StartAt,
    group: Option<Group>,
    settings: &mut TranscodeSettings,
) -> EncoderPlan {
    let default = if at.event_playlist {
        EncoderPreset::Superfast
    } else {
        EncoderPreset::Veryfast
    };
    let configured = settings
        .video
        .encoder_preset
        .filter(|preset| *preset != EncoderPreset::Auto);
    let workers = group.map_or(1, |group| group.workers);
    let learning = state.plan_preset(job, default, at.preset, workers, settings);
    let steps_allowed = state.config.transcoding().playback_steps().is_some();
    let x264 = learning
        .as_ref()
        .is_some_and(|learning| learning.key.encoder == "libx264");
    let steppable =
        steps_allowed && group.is_none() && !at.event_playlist && configured.is_none() && x264;
    if steppable {
        settings.video.x264_reference_frames = Some(STEPPED_REFERENCE_FRAMES);
    }
    EncoderPlan {
        playback_steps: steppable.then_some(default),
        learning,
    }
}

/// The facts `JobPacing::for_stream` looks at.
fn paced_stream(job: &EncodingJob, segment_length: i32) -> PacedStream {
    let protocol = match job.media_source.protocol {
        MediaProtocol::File => InputProtocol::File,
        MediaProtocol::Http => InputProtocol::Http,
        _ => InputProtocol::Other,
    };
    let input = match (&job.video_stream, job.media_source.video_type) {
        (None, _) => StreamInput::Audio,
        (Some(_), None | Some(VideoType::VideoFile)) => StreamInput::VideoFile,
        (Some(_), Some(_)) => StreamInput::OtherVideo,
    };
    PacedStream {
        protocol,
        input,
        runtime_ticks: job.media_source.run_time_ticks,
        kind: TranscodingJobKind::Hls,
        segment_length_seconds: i64::from(segment_length),
    }
}

/// Ends a segment request when its response is done
/// (`Response.OnCompleted`): the download position moves to the
/// segment's end and the job's request count drops.
pub(crate) struct SegmentServed {
    manager: Arc<TranscodeManager>,
    job: Arc<TranscodingJob>,
    /// Where the download position moves (none for the legacy routes).
    end_ticks: Option<i64>,
}

impl SegmentServed {
    /// A guard ending `job`'s request, for the legacy routes.
    pub(crate) fn without_position(
        manager: Arc<TranscodeManager>,
        job: Arc<TranscodingJob>,
    ) -> Self {
        Self {
            manager,
            job,
            end_ticks: None,
        }
    }
}

impl Drop for SegmentServed {
    fn drop(&mut self) {
        if let Some(end) = self.end_ticks {
            let position = self
                .job
                .download_position_ticks()
                .map_or(end, |position| position.max(end));
            self.job.set_download_position(position);
        }
        self.manager.end_request(&self.job);
    }
}

/// `GetSegmentResult`: waits until the segment is complete (the next one
/// exists or ffmpeg has stopped) and sends it.
async fn serve(
    call: &HlsCall,
    output: &HlsFiles,
    request: &SegmentRequest,
    running: Option<Arc<TranscodingJob>>,
    job: &EncodingJob,
) -> Result<Response, ApiError> {
    // Recorded once the stream is let through the user's limit.
    let segment_ticks = i64::from(request.segment_length) * ticks::PER_SECOND;
    call.state.media.transcode_summaries.record(&ServedRequest {
        job,
        backend: BackendKind::Ffmpeg,
        container: &request.extension,
        position_ticks: Some(i64::from(request.segment_id.max(0)) * segment_ticks),
    });
    let path = output.segment(request.segment_id);
    let guard = running.clone().map(|running| SegmentServed {
        manager: Arc::clone(&call.state.media.transcodes),
        job: running,
        end_ticks: Some(
            job.request
                .current_runtime_ticks
                .saturating_add(job.request.actual_segment_length_ticks),
        ),
    });
    if let Some(running) = &running {
        wait_until_complete(output, request.segment_id, running).await;
    }
    if !tokio::fs::try_exists(&path).await.unwrap_or(false) {
        tracing::warn!(path = %path.display(), "cannot serve an HLS segment that was never written");
        return Err(ApiError::Exception(StatusCode::NOT_FOUND));
    }
    let content_type = file_response::served_type(
        mime_types::mime_type_or_octet_stream(&path.to_string_lossy()),
        ServedTypes::Media,
    );
    let file = ServedFile {
        path: &path,
        content_type: &content_type,
        download_name: None,
    };
    let keep: Box<dyn Any + Send + Sync> = match guard {
        Some(guard) => Box::new(guard),
        None => Box::new(()),
    };
    file_response::ffmpeg_output_keeping(&call.method, &call.headers, file, keep).await
}

/// Polls until segment `index` is complete or ffmpeg has stopped; a
/// segment behind the encoder is complete already.
async fn wait_until_complete(output: &HlsFiles, index: i32, running: &TranscodingJob) {
    let path = output.segment(index);
    let next = output.segment(index + 1);
    if running.is_parallel() {
        // A chunk's segment is complete once the next one in the same
        // chunk exists, or its worker has finished; the fMP4 header (-1,
        // in no chunk) once it and segment 0 exist.
        while !running.has_exited() {
            let complete = match running.chunk_status(index) {
                Some(chunk) => chunk.done || (index + 1 < chunk.end && exists(&next).await),
                None => index < 0 && exists(&next).await,
            };
            if complete && exists(&path).await {
                return;
            }
            tokio::select! {
                () = tokio::time::sleep(SEGMENT_POLL) => {}
                () = running.wait_exit() => {}
            }
        }
        return;
    }
    if exists(&path).await
        && !running.has_exited()
        && output
            .newest_segment(running)
            .await
            .is_some_and(|current| index < current)
    {
        return;
    }
    while !running.has_exited() {
        if exists(&path).await && exists(&next).await {
            return;
        }
        tokio::select! {
            () = tokio::time::sleep(SEGMENT_POLL) => {}
            () = running.wait_exit() => {}
        }
    }
}

/// Whether `path` exists, looked at off the async worker.
async fn exists(path: &Path) -> bool {
    tokio::fs::try_exists(path).await.unwrap_or(false)
}

/// `GetLiveHlsStream`: starts an ffmpeg event playlist (segments named
/// for the legacy `hls/<stem>/` routes) unless one is written already,
/// waits for its first segments, and answers with the playlist text.
///
/// # Errors
/// No ffmpeg (500), or the playlist cannot be read.
pub async fn live_playlist(
    call: &HlsCall,
    job: EncodingJob,
    segment_length: i32,
    extension: &str,
) -> Result<String, ApiError> {
    let state = &call.state;
    let ffmpeg = state
        .media
        .ffmpeg
        .clone()
        .ok_or_else(stream_routes::no_transcoder)?;
    let manager = Arc::clone(&state.media.transcodes);
    let output = HlsFiles::of(call, &job, extension);
    let mut started = None;
    if !tokio::fs::try_exists(&output.playlist)
        .await
        .unwrap_or(false)
    {
        let lock = manager.lock(&output.playlist).await;
        if !tokio::fs::try_exists(&output.playlist)
            .await
            .unwrap_or(false)
        {
            let _reservation = stream_limit::check(state, &job.request)?;
            let at = StartAt {
                segment_length,
                start_number: 0,
                event_playlist: true,
                wait_for: None,
                preset: None,
            };
            let running = start(call, &job, &ffmpeg, &output, at).await?;
            let minimum =
                job.request
                    .min_segments
                    .unwrap_or(if segment_length >= 10 { 2 } else { 3 });
            wait_for_segments(&output.playlist, minimum, &running).await;
            started = Some(running);
        }
        drop(lock);
    }
    let running =
        started.or_else(|| manager.begin_request(&output.playlist, TranscodingJobKind::Hls));
    if let Some(running) = running {
        manager.end_request(&running);
    }
    let text = file_response::read_ffmpeg_text(&output.playlist)
        .await
        .map_err(|error| ApiError::Internal(error.to_string()))?;
    Ok(live_text(&text, &output))
}

/// `WaitForMinimumSegmentCount`: until the playlist lists `minimum`
/// segments, or `job` has stopped. Jellyfin waits until the request is
/// cancelled, so a source shorter than `minimum` segments, or an ffmpeg
/// that fails at once, kept the request (and the playlist's lock) waiting
/// for good.
async fn wait_for_segments(playlist: &Path, minimum: i32, job: &TranscodingJob) {
    loop {
        // Looked at before the read: the last read comes after the exit.
        let exited = job.has_exited();
        if let Ok(text) = file_response::read_ffmpeg_text(playlist).await {
            let count = text
                .lines()
                .filter(|line| line.to_ascii_uppercase().contains("#EXTINF:"))
                .count();
            if i32::try_from(count).unwrap_or(i32::MAX) >= minimum {
                return;
            }
        }
        if exited {
            return;
        }
        tokio::select! {
            () = tokio::time::sleep(SEGMENT_POLL) => {}
            () = job.wait_exit() => {}
        }
    }
}

/// `GetLivePlaylistText`: an fMP4 header found under the legacy route.
fn live_text(text: &str, output: &HlsFiles) -> String {
    if output.extension != ".mp4" {
        return text.to_owned();
    }
    let stem = output.stem();
    let header = format!("{stem}-1.mp4");
    text.replace(&header, &format!("hls/{stem}/{header}"))
}

/// The folder ffmpeg writes a playlist and its segments into.
pub(crate) fn output_folder(playlist: &Path) -> &Path {
    playlist.parent().unwrap_or(playlist)
}
