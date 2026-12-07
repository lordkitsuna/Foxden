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
use std::time::SystemTime;

use axum::http::StatusCode;
use axum::response::Response;
use jf_core::VideoType;
use jf_core::md5_guid;
use jf_core::mime_types;
use jf_media::EncodingJob;
use jf_media::adaptive_presets::PresetChoice;
use jf_media::command_line::ChunkFiles;
use jf_media::command_line::ChunkOutput;
use jf_media::command_line::CommandLine;
use jf_media::command_line::HlsOutput;
use jf_media::command_line::TranscodeSettings;
use jf_media::cpu_cores;
use jf_media::encoder_speeds::SpeedLearning;
use jf_media::ffmpeg_binary::FfmpegBinary;
use jf_media::ffmpeg_command::FfmpegCommand;
use jf_media::job_pacing::InputProtocol;
use jf_media::job_pacing::JobPacing;
use jf_media::job_pacing::PacedStream;
use jf_media::job_pacing::StreamInput;
use jf_media::media_source::MediaProtocol;
use jf_media::segment_workers::Chunk;
use jf_media::segment_workers::ParallelPlan;
use jf_media::transcode_manager;
use jf_media::transcode_manager::JobFiles;
use jf_media::transcode_manager::JobStart;
use jf_media::transcode_manager::TranscodeManager;
use jf_media::transcoding_job::JobIdentity;
use jf_media::transcoding_job::TranscodingJob;
use jf_media::transcoding_job::TranscodingJobKind;
use jf_media::video_arguments::EncoderPreset;

use crate::ApiError;
use crate::AppState;
use crate::HlsCall;
use crate::burn_in_files;
use crate::encoding_settings::EncodingSettings;
use crate::file_response;
use crate::file_response::ServedFile;
use crate::stream_routes;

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

/// Where a playback's ffmpeg writes.
#[derive(Debug, Clone)]
struct Output {
    playlist: PathBuf,
    extension: String,
}

impl Output {
    /// `GetSegmentPath`: `<stem><index><ext>` beside the playlist.
    fn segment(&self, index: i32) -> PathBuf {
        let stem = self.stem();
        self.playlist
            .with_file_name(format!("{stem}{index}{}", self.extension))
    }

    fn stem(&self) -> String {
        self.playlist
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// `GetLastTranscodingFile`: the segment written last.
    async fn last_file(&self) -> Option<PathBuf> {
        let directory = self.playlist.parent()?;
        let prefix = self.stem().to_lowercase();
        let mut entries = tokio::fs::read_dir(directory).await.ok()?;
        let mut last: Option<(SystemTime, PathBuf)> = None;
        while let Ok(Some(entry)) = entries.next_entry().await {
            let path = entry.path();
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            if !name.starts_with(&prefix) || !name.ends_with(&self.extension) {
                continue;
            }
            let Ok(modified) = entry
                .metadata()
                .await
                .and_then(|metadata| metadata.modified())
            else {
                continue;
            };
            if last.as_ref().is_none_or(|(time, _)| modified > *time) {
                last = Some((modified, path));
            }
        }
        last.map(|(_, path)| path)
    }

    /// `GetCurrentTranscodingIndex`: the last segment's index while the
    /// job runs.
    async fn current_index(&self, manager: &TranscodeManager) -> Option<i32> {
        let job = manager.job_for_path(&self.playlist, TranscodingJobKind::Hls)?;
        if job.has_exited() {
            return None;
        }
        if let Some(frontier) = job.parallel_frontier() {
            return Some(frontier);
        }
        let file = self.last_file().await?;
        let stem = file.file_stem()?.to_string_lossy().into_owned();
        stem.get(self.stem().len()..)?.parse().ok()
    }
}

/// `StreamingHelpers.GetOutputFilePath`: one output per media file, user
/// agent, device and play session.
fn output(call: &HlsCall, job: &EncodingJob, extension: &str) -> Output {
    let data = format!(
        "{}-{}-{}-{}",
        job.media_source.path.as_deref().unwrap_or_default(),
        call.user_agent(),
        job.request.device_id.as_deref().unwrap_or_default(),
        job.request.play_session_id.as_deref().unwrap_or_default()
    );
    let name = md5_guid(&data).simple().to_string();
    Output {
        playlist: call.state.transcode_folder().join(format!("{name}.m3u8")),
        extension: extension.to_owned(),
    }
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
        .ffmpeg
        .clone()
        .ok_or_else(stream_routes::no_transcoder)?;
    let manager = Arc::clone(&state.transcodes);
    let output = output(call, &job, &request.extension);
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
    output: &Output,
    request: &SegmentRequest,
    current: Option<i32>,
) -> Result<Arc<TranscodingJob>, ApiError> {
    tracing::debug!(
        segment = request.segment_id,
        ?current,
        "starting ffmpeg for an HLS segment"
    );
    let manager = &call.state.transcodes;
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
    if current.is_some()
        && !group
        && let Some(last) = output.last_file().await
    {
        let _ = tokio::fs::remove_file(&last).await;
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
    output: &Output,
    request: &SegmentRequest,
) -> Option<PresetStep> {
    let state = &call.state;
    let rule = state.config.transcoding().playback_steps()?;
    let manager = &state.transcodes;
    let running = manager.job_for_path(&output.playlist, TranscodingJobKind::Hls)?;
    let encode = running.running_encode()?;
    let at = output.current_index(manager).await?;
    let others = manager.active_jobs().len().saturating_sub(1);
    let choice = rule.step(&state.encoder_speeds, &encode, others)?;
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
    output: &Output,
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
    let start_ticks = job.request.current_runtime_ticks
        + i64::from(step.at - request.segment_id) * job.request.actual_segment_length_ticks;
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

/// Where and how a job starts.
#[derive(Debug, Clone)]
struct StartAt {
    segment_length: i32,
    start_number: i32,
    event_playlist: bool,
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
    output: &Output,
    at: StartAt,
) -> Result<Arc<TranscodingJob>, ApiError> {
    let state = &call.state;
    let prepared = Box::pin(burn_in_files::prepare(state, job)).await?;
    let job = prepared.as_deref().unwrap_or(job);
    let mut settings = EncodingSettings::read(&state.config).transcode();
    let encoder = plan_encoder(state, job, &at, &mut settings);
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
    let parallel = parallel_plan(state, job, &at, &settings, ffmpeg, output, logs);
    let (learning, playback_steps) = if parallel.is_some() {
        (None, None)
    } else {
        (encoder.learning, encoder.playback_steps)
    };
    let start = JobStart {
        identity: JobIdentity {
            kind: TranscodingJobKind::Hls,
            path: output.playlist.clone(),
            play_session_id: job.request.play_session_id.clone(),
            device_id: job.request.device_id.clone(),
            live_stream_id: job.request.live_stream_id.clone(),
        },
        command: FfmpegCommand {
            arguments,
            working_directory: None,
            log_file,
            runtime_ticks: job.media_source.run_time_ticks,
            start_ticks: job.request.start_time_ticks,
        },
        wait_for: at.wait_for,
        settle: Duration::ZERO,
        pacing: JobPacing::for_stream(&paced_stream(job, at.segment_length)),
        learning,
        playback_steps,
        parallel,
    };
    state
        .transcodes
        .start(ffmpeg, start)
        .await
        .map_err(|error| {
            tracing::error!("{error}");
            ApiError::Exception(StatusCode::INTERNAL_SERVER_ERROR)
        })
}

const TICKS_PER_SECOND: i64 = 10_000_000;

/// Where a job's ffmpeg (or each of its workers) logs.
#[derive(Debug, Clone)]
struct WorkerLogs {
    folder: PathBuf,
    prefix: &'static str,
    source_id: String,
}

impl WorkerLogs {
    fn of(state: &AppState, job: &EncodingJob) -> Self {
        Self {
            folder: state.environment.paths.log_dir.clone(),
            prefix: log_prefix(job),
            source_id: job
                .request
                .media_source_id
                .clone()
                .unwrap_or_else(|| job.media_source.id.clone()),
        }
    }

    /// A new log file's path.
    fn next_file(&self) -> PathBuf {
        transcode_manager::ffmpeg_log_file(&self.folder, self.prefix, &self.source_id)
    }
}

/// What a chunk's command is made from.
struct ChunkCommandParts {
    job: EncodingJob,
    settings: TranscodeSettings,
    version: Vec<u32>,
    playlist: PathBuf,
    segment_length: i32,
    threads: usize,
    /// The group's first segment (its chunk writes the shared files).
    first: i32,
    logs: WorkerLogs,
}

impl ChunkCommandParts {
    /// The worker's command for `chunk`.
    fn command(&self, chunk: Chunk) -> FfmpegCommand {
        let segment_ticks = i64::from(self.segment_length) * TICKS_PER_SECOND;
        let line = CommandLine {
            job: &self.job,
            settings: &self.settings,
            ffmpeg_version: &self.version,
        };
        let start_ticks = i64::from(chunk.first) * segment_ticks;
        let files = if chunk.first == self.first {
            ChunkFiles::Shared
        } else {
            ChunkFiles::Own
        };
        let chunk_output = ChunkOutput {
            start_ticks,
            end_ticks: chunk
                .count
                .map(|count| i64::from(chunk.first + count) * segment_ticks),
            threads: self.threads,
            files,
        };
        let hls = HlsOutput {
            playlist: &self.playlist,
            segment_length: self.segment_length,
            event_playlist: false,
            start_number: i64::from(chunk.first),
        };
        FfmpegCommand {
            arguments: line.hls_chunk(hls, chunk_output),
            working_directory: None,
            log_file: self.logs.next_file(),
            runtime_ticks: self.job.media_source.run_time_ticks,
            start_ticks: Some(start_ticks),
        }
    }
}

/// The segment-parallel plan for a job starting `at` (ADR 0024): HLS VOD
/// video encodes with more than one chunk to go, when the host has room
/// for several workers; their threads split the cores.
fn parallel_plan(
    state: &AppState,
    job: &EncodingJob,
    at: &StartAt,
    settings: &TranscodeSettings,
    ffmpeg: &FfmpegBinary,
    output: &Output,
    logs: WorkerLogs,
) -> Option<ParallelPlan> {
    let encodes = job.is_video_request && job.video_stream.is_some() && !job.copies_video();
    if at.event_playlist || !encodes {
        return None;
    }
    let options = state.config.transcoding();
    let cores = cpu_cores::logical();
    let others = state.transcodes.active_jobs().len();
    let workers = options.segment_workers(cpu_cores::physical(), others);
    let runtime = job.media_source.run_time_ticks.filter(|ticks| *ticks > 0)?;
    let length = at.segment_length.max(1);
    let segment_ticks = i64::from(length) * TICKS_PER_SECOND;
    let end = i32::try_from((runtime + segment_ticks - 1) / segment_ticks).ok()?;
    let chunk_seconds = i32::try_from(options.segment_parallel_chunk_seconds).unwrap_or(i32::MAX);
    let chunk_segments = (chunk_seconds / length).max(1);
    let first = at.start_number;
    if workers < 2 || end - first <= chunk_segments {
        return None;
    }
    tracing::info!(
        workers,
        chunk_segments,
        first,
        end,
        "segment-parallel encode"
    );
    let parts = ChunkCommandParts {
        job: job.clone(),
        settings: settings.clone(),
        version: ffmpeg.version.clone(),
        playlist: output.playlist.clone(),
        segment_length: length,
        threads: (cores / workers).max(1),
        first,
        logs,
    };
    let segments = output.clone();
    Some(ParallelPlan {
        workers,
        chunk_segments,
        first,
        end,
        first_start_ticks: i64::from(first) * segment_ticks,
        segment_ticks,
        command: Arc::new(move |chunk| parts.command(chunk)),
        segment_path: Arc::new(move |index| segments.segment(index)),
    })
}

/// How a job's encoder preset is chosen, learned and changed.
struct EncoderPlan {
    learning: Option<SpeedLearning>,
    playback_steps: Option<EncoderPreset>,
}

/// The preset of a job starting `at` (set in `settings`, ADR 0025):
/// Jellyfin's veryfast (superfast for event playlists), the learned one
/// or the one a change chose; VOD x264 encodes may change it during
/// playback when no preset is configured (x265's parameter sets differ
/// between presets).
fn plan_encoder(
    state: &AppState,
    job: &EncodingJob,
    at: &StartAt,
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
    let learning = state.plan_preset(job, default, at.preset, settings);
    let steps_allowed = state.config.transcoding().playback_steps().is_some();
    let x264 = learning
        .as_ref()
        .is_some_and(|learning| learning.key.encoder == "libx264");
    let steppable = steps_allowed && !at.event_playlist && configured.is_none() && x264;
    if steppable {
        settings.video.x264_reference_frames = Some(STEPPED_REFERENCE_FRAMES);
    }
    EncoderPlan {
        playback_steps: steppable.then_some(default),
        learning,
    }
}

/// `FFmpeg.Transcode-`, or `Remux-`/`DirectStream-` when the video (and
/// the audio) are copied.
fn log_prefix(job: &EncodingJob) -> &'static str {
    match (job.is_video_request, job.copies_video(), job.copies_audio()) {
        (true, true, true) | (false, _, true) => "FFmpeg.Remux-",
        (true, true, false) => "FFmpeg.DirectStream-",
        _ => "FFmpeg.Transcode-",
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
    output: &Output,
    request: &SegmentRequest,
    running: Option<Arc<TranscodingJob>>,
    job: &EncodingJob,
) -> Result<Response, ApiError> {
    let path = output.segment(request.segment_id);
    let guard = running.clone().map(|running| SegmentServed {
        manager: Arc::clone(&call.state.transcodes),
        job: running,
        end_ticks: Some(
            job.request.current_runtime_ticks + job.request.actual_segment_length_ticks,
        ),
    });
    if let Some(running) = &running {
        wait_until_complete(output, request.segment_id, running).await;
    }
    if !tokio::fs::try_exists(&path).await.unwrap_or(false) {
        tracing::warn!(path = %path.display(), "cannot serve an HLS segment that was never written");
        return Err(ApiError::Exception(StatusCode::NOT_FOUND));
    }
    let content_type = mime_types::mime_type_or_octet_stream(&path.to_string_lossy());
    let file = ServedFile {
        path: &path,
        content_type: &content_type,
        download_name: None,
    };
    let keep: Box<dyn Any + Send + Sync> = match guard {
        Some(guard) => Box::new(guard),
        None => Box::new(()),
    };
    file_response::physical_file_keeping(&call.method, &call.headers, file, keep).await
}

/// Polls until segment `index` is complete or ffmpeg has stopped; a
/// segment behind the encoder is complete already.
async fn wait_until_complete(output: &Output, index: i32, running: &TranscodingJob) {
    let path = output.segment(index);
    let next = output.segment(index + 1);
    let exists = |path: &Path| std::fs::metadata(path).is_ok();
    if running.is_parallel() {
        // A chunk's segment is complete once the next one in the same
        // chunk exists, or its worker has finished; the fMP4 header (-1,
        // in no chunk) once it and segment 0 exist.
        while !running.has_exited() {
            let complete = match running.chunk_status(index) {
                Some(chunk) => chunk.done || (index + 1 < chunk.end && exists(&next)),
                None => index < 0 && exists(&next),
            };
            if exists(&path) && complete {
                return;
            }
            tokio::select! {
                () = tokio::time::sleep(SEGMENT_POLL) => {}
                () = running.wait_exit() => {}
            }
        }
        return;
    }
    if exists(&path) && !running.has_exited() {
        let file = output.last_file().await;
        let current = file.as_deref().and_then(Path::file_stem).and_then(|stem| {
            stem.to_string_lossy()
                .get(output.stem().len()..)
                .and_then(|rest| rest.parse::<i32>().ok())
        });
        if current.is_some_and(|current| index < current) {
            return;
        }
    }
    while !running.has_exited() {
        if exists(&path) && exists(&next) {
            return;
        }
        tokio::select! {
            () = tokio::time::sleep(SEGMENT_POLL) => {}
            () = running.wait_exit() => {}
        }
    }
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
        .ffmpeg
        .clone()
        .ok_or_else(stream_routes::no_transcoder)?;
    let manager = Arc::clone(&state.transcodes);
    let output = output(call, &job, extension);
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
            let at = StartAt {
                segment_length,
                start_number: 0,
                event_playlist: true,
                wait_for: None,
                preset: None,
            };
            started = Some(start(call, &job, &ffmpeg, &output, at).await?);
            let minimum =
                job.request
                    .min_segments
                    .unwrap_or(if segment_length >= 10 { 2 } else { 3 });
            wait_for_segments(&output.playlist, minimum).await;
        }
        drop(lock);
    }
    let running =
        started.or_else(|| manager.begin_request(&output.playlist, TranscodingJobKind::Hls));
    if let Some(running) = running {
        manager.end_request(&running);
    }
    let text = tokio::fs::read_to_string(&output.playlist)
        .await
        .map_err(|error| ApiError::Internal(error.to_string()))?;
    Ok(live_text(&text, &output))
}

/// `WaitForMinimumSegmentCount`: until the playlist lists `minimum`
/// segments.
async fn wait_for_segments(playlist: &Path, minimum: i32) {
    loop {
        if let Ok(text) = tokio::fs::read_to_string(playlist).await {
            let count = text
                .lines()
                .filter(|line| line.to_ascii_uppercase().contains("#EXTINF:"))
                .count();
            if i32::try_from(count).unwrap_or(i32::MAX) >= minimum {
                return;
            }
        }
        tokio::time::sleep(SEGMENT_POLL).await;
    }
}

/// `GetLivePlaylistText`: an fMP4 header found under the legacy route.
fn live_text(text: &str, output: &Output) -> String {
    if output.extension != ".mp4" {
        return text.to_owned();
    }
    let stem = output.stem();
    let header = format!("{stem}-1.mp4");
    text.replace(&header, &format!("hls/{stem}/{header}"))
}
