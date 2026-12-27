//! Progressive streams through ffmpeg (`GetVideoStream` and
//! `AudioHelper.GetAudioStream` when not static,
//! `FileStreamResponseHelpers.GetTranscodedFile`): one output file per
//! media file, user agent, device and play session in the transcode
//! folder, started under its lock unless it exists already, and sent while
//! ffmpeg writes it (`ProgressiveFileStream`): the reader waits for more
//! bytes while the job runs, records what the client has downloaded, and
//! ends the request when the response is dropped. No range support.

use std::io;
use std::path::Path;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::task::Context;
use std::task::Poll;
use std::task::ready;
use std::time::Duration;
use std::time::Instant;

use axum::body::Body;
use axum::http::HeaderValue;
use axum::http::Method;
use axum::http::header;
use axum::response::Response;
use foxden_core::mime_types;
use foxden_media::EncodingJob;
use foxden_media::command_line::CommandLine;
use foxden_media::encoder_preset::EncoderPreset;
use foxden_media::ffmpeg_binary::FfmpegBinary;
use foxden_media::ffmpeg_command::FfmpegCommand;
use foxden_media::job_pacing::InputProtocol;
use foxden_media::job_pacing::JobPacing;
use foxden_media::job_pacing::PacedStream;
use foxden_media::job_pacing::StreamInput;
use foxden_media::media_backend::BackendKind;
use foxden_media::media_source::MediaProtocol;
use foxden_media::transcode_manager;
use foxden_media::transcode_manager::JobFiles;
use foxden_media::transcode_manager::JobStart;
use foxden_media::transcode_manager::TranscodeManager;
use foxden_media::transcoding_job::JobIdentity;
use foxden_media::transcoding_job::TranscodingJob;
use foxden_media::transcoding_job::TranscodingJobKind;
use foxden_os::Confinement;
use tokio::io::AsyncRead;
use tokio::io::ReadBuf;
use tokio::time::Sleep;

use crate::ApiError;
use crate::AppState;
use crate::config::encoding_settings::EncodingSettings;
use crate::http::file_response;
use crate::http::file_response::ServedTypes;
use crate::playback::stream_limit;
use crate::playback::stream_limit::StreamKey;
use crate::playback::stream_routes;
use crate::playback::transcode_summaries::ServedRequest;
use crate::subtitles::burn_in_files;

/// How long the reader waits between looks for more bytes.
const READ_POLL: Duration = Duration::from_millis(50);
/// Without a job, the reader gives up waiting after this long.
const UNWATCHED_TIMEOUT: Duration = Duration::from_secs(30);
/// A progressive video job's longest extra wait once its output exists
/// (Jellyfin's fixed 1 s; it ends early once the output has grown).
const VIDEO_SETTLE: Duration = Duration::from_secs(1);

/// A progressive transcode request.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ProgressiveCall<'a> {
    pub state: &'a AppState,
    pub method: &'a Method,
    pub user_agent: &'a str,
    /// The `VideosController` route (else `AudioController`).
    pub video: bool,
}

/// `GetStreamingState`'s output container: the request's, else the
/// URL's extension, else one inferred from the codecs or the source
/// (`GetOutputFileExtension`); without its dot, `mpegts` as `ts` and
/// `matroska` as `mkv`.
pub(crate) fn output_container(job: &EncodingJob, url_extension: Option<&str>) -> String {
    let given = job
        .request
        .container
        .clone()
        .filter(|container| !container.is_empty())
        .or_else(|| url_extension.map(str::to_owned))
        .filter(|container| !container.is_empty());
    let container = given.unwrap_or_else(|| inferred_extension(job));
    let container = container.trim_start_matches('.').to_owned();
    match container.to_ascii_lowercase().as_str() {
        "mpegts" => "ts".to_owned(),
        "matroska" => "mkv".to_owned(),
        _ => container,
    }
}

/// `GetOutputFileExtension` without a URL extension.
fn inferred_extension(job: &EncodingJob) -> String {
    let request = &job.request;
    let codec = |value: &Option<String>| value.as_deref().unwrap_or_default().to_ascii_lowercase();
    if job.is_video_request {
        let video = match codec(&request.video_codec).as_str() {
            "h264" => Some("ts"),
            "hevc" | "av1" => Some("mp4"),
            "theora" => Some("ogv"),
            "vp8" | "vp9" | "vpx" => Some("webm"),
            "wmv" => Some("asf"),
            _ => None,
        };
        if let Some(extension) = video {
            return extension.to_owned();
        }
    } else {
        let audio = match codec(&request.audio_codec).as_str() {
            "aac" => Some("aac"),
            "mp3" => Some("mp3"),
            "vorbis" => Some("ogg"),
            "wma" => Some("wma"),
            _ => None,
        };
        if let Some(extension) = audio {
            return extension.to_owned();
        }
    }
    job.media_source
        .container
        .as_deref()
        .and_then(|containers| containers.split(',').next())
        .unwrap_or("ts")
        .trim()
        .to_owned()
}

/// `GetTranscodedFile`.
///
/// # Errors
/// No ffmpeg, or ffmpeg cannot start (500).
pub(crate) async fn transcode(
    call: ProgressiveCall<'_>,
    job: &EncodingJob,
    container: &str,
) -> Result<Response, ApiError> {
    let state = call.state;
    let output = output_path(state, job, call.user_agent, container);
    let content_type = file_response::served_type(
        mime_types::mime_type_or_octet_stream(&output.to_string_lossy()),
        ServedTypes::Media,
    )
    .into_owned();
    if *call.method == Method::HEAD {
        return response(Body::empty(), &content_type);
    }
    let ffmpeg = state
        .media
        .ffmpeg
        .clone()
        .ok_or_else(stream_routes::no_transcoder)?;
    let manager = Arc::clone(&state.media.transcodes);
    let lock = manager.lock(&output).await;
    let running = if tokio::fs::try_exists(&output).await.unwrap_or(false) {
        manager.begin_request(&output, TranscodingJobKind::Progressive)
    } else {
        let _reservation = stream_limit::check(state, &job.request)?;
        replace_earlier(&manager, job, &output).await;
        Some(Box::pin(start_job(&call, job, container, &output, &ffmpeg)).await?)
    };
    state.media.transcode_summaries.record(&ServedRequest {
        job,
        backend: BackendKind::Ffmpeg,
        container,
        position_ticks: job.request.start_time_ticks,
    });
    let file = match file_response::open_ffmpeg_output(&output).await {
        Ok(file) => file,
        Err(error) => {
            // The request counted on the job ends here, as the reader's
            // drop would end it: ffmpeg must not run on for nobody.
            if let Some(job) = &running {
                manager.end_request(job);
            }
            return Err(ApiError::Internal(error.to_string()));
        }
    };
    drop(lock);
    let reader = ProgressiveReader {
        file,
        job: running,
        manager,
        delay: None,
        downloaded: 0,
        started: Instant::now(),
        final_pass: false,
    };
    response(file_response::body_from_reader(reader), &content_type)
}

/// Stops the user's progressive jobs of the same stream (play session,
/// device and item) that write another output: the output's name also
/// holds the user agent and the container, so without this one stream
/// could start any number of ffmpeg jobs, each let through the user's
/// limit as the stream going on. A stream has one progressive job; the
/// newest request wins, as a player asking again wants the new answer.
async fn replace_earlier(manager: &TranscodeManager, job: &EncodingJob, output: &Path) {
    let Some(user_id) = job.request.user_id else {
        return;
    };
    let stream = StreamKey::of_request(&job.request);
    let earlier = |running: &TranscodingJob| {
        let identity = &running.identity;
        identity.kind == TranscodingJobKind::Progressive
            && identity.user_id == Some(user_id)
            && identity.path.as_path() != output
            && StreamKey::of_identity(identity) == stream
    };
    manager.kill_where(earlier, JobFiles::Delete).await;
}

/// Starts ffmpeg writing `output` (subtitle files and fonts made ready
/// first, the preset planned).
async fn start_job(
    call: &ProgressiveCall<'_>,
    job: &EncodingJob,
    container: &str,
    output: &Path,
    ffmpeg: &FfmpegBinary,
) -> Result<Arc<TranscodingJob>, ApiError> {
    let state = call.state;
    let prepared = Box::pin(burn_in_files::prepare(state, job)).await?;
    let job = prepared.as_deref().unwrap_or(job);
    let mut settings = EncodingSettings::read(&state.config).transcode();
    let learning = if call.video {
        state.plan_preset(job, EncoderPreset::Superfast, None, 1, &mut settings)
    } else {
        None
    };
    let line = CommandLine {
        job,
        settings: &settings,
        ffmpeg_version: &ffmpeg.version,
    };
    let arguments = if call.video {
        line.progressive_video(output, EncoderPreset::Superfast)
    } else {
        line.progressive_audio(output, container)
    };
    let confinement = job.confinement(&ffmpeg.ffmpeg, output.parent().unwrap_or(output));
    let mut start = job_start(state, job, output, arguments, confinement).await;
    start.learning = learning;
    state
        .media
        .transcodes
        .start(ffmpeg, start)
        .await
        .map_err(stream_routes::start_error)
}

/// `FileStreamResult`: 200 with the type and `Accept-Ranges: none`,
/// inert (`file_response::make_inert`).
fn response(body: Body, content_type: &str) -> Result<Response, ApiError> {
    let mut response = Response::new(body);
    let headers = response.headers_mut();
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("none"));
    let value = HeaderValue::from_str(content_type)
        .map_err(|error| ApiError::Internal(error.to_string()))?;
    headers.insert(header::CONTENT_TYPE, value);
    file_response::make_inert(headers);
    Ok(response)
}

/// `GetOutputFilePath` with `container`'s extension.
fn output_path(state: &AppState, job: &EncodingJob, user_agent: &str, container: &str) -> PathBuf {
    let data = format!(
        "{}-{user_agent}-{}-{}",
        job.media_source.path.as_deref().unwrap_or_default(),
        job.request.device_id.as_deref().unwrap_or_default(),
        job.request.play_session_id.as_deref().unwrap_or_default()
    );
    let name = foxden_core::md5_guid(&data).simple().to_string();
    state
        .transcode_folder()
        .join(format!("{name}.{}", container.to_lowercase()))
}

/// The job ffmpeg runs for `output`.
async fn job_start(
    state: &AppState,
    job: &EncodingJob,
    output: &Path,
    arguments: Vec<String>,
    confinement: Confinement,
) -> JobStart {
    let log_folder = state.environment.paths.log_dir.clone();
    let _ = tokio::fs::create_dir_all(&log_folder).await;
    let source_id = job
        .request
        .media_source_id
        .clone()
        .unwrap_or_else(|| job.media_source.id.clone());
    let prefix = match (job.is_video_request, job.copies_video(), job.copies_audio()) {
        (true, true, true) | (false, _, true) => "FFmpeg.Remux-",
        (true, true, false) => "FFmpeg.DirectStream-",
        _ => "FFmpeg.Transcode-",
    };
    let input_video = job.video_stream.is_some();
    JobStart {
        identity: JobIdentity {
            kind: TranscodingJobKind::Progressive,
            path: output.to_path_buf(),
            play_session_id: job.request.play_session_id.clone(),
            device_id: job.request.device_id.clone(),
            live_stream_id: job.request.live_stream_id.clone(),
            user_id: job.request.user_id,
            item_id: job.request.item_id,
        },
        command: FfmpegCommand {
            arguments,
            working_directory: None,
            log_file: transcode_manager::ffmpeg_log_file(&log_folder, prefix, &source_id),
            runtime_ticks: job.media_source.run_time_ticks,
            start_ticks: job.request.start_time_ticks,
            confinement,
        },
        wait_for: None,
        settle: if input_video {
            VIDEO_SETTLE
        } else {
            Duration::ZERO
        },
        pacing: JobPacing::for_stream(&paced_stream(job)),
        learning: None,
        playback_steps: None,
        parallel: None,
    }
}

fn paced_stream(job: &EncodingJob) -> PacedStream {
    let protocol = match job.media_source.protocol {
        MediaProtocol::File => InputProtocol::File,
        MediaProtocol::Http => InputProtocol::Http,
        _ => InputProtocol::Other,
    };
    let input = match (&job.video_stream, job.media_source.video_type) {
        (None, _) => StreamInput::Audio,
        (Some(_), None | Some(foxden_core::VideoType::VideoFile)) => StreamInput::VideoFile,
        (Some(_), Some(_)) => StreamInput::OtherVideo,
    };
    PacedStream {
        protocol,
        input,
        runtime_ticks: job.media_source.run_time_ticks,
        kind: TranscodingJobKind::Progressive,
        segment_length_seconds: 0,
    }
}

/// `ProgressiveFileStream`: reads the output as ffmpeg writes it.
struct ProgressiveReader {
    file: tokio::fs::File,
    job: Option<Arc<TranscodingJob>>,
    manager: Arc<TranscodeManager>,
    delay: Option<Pin<Box<Sleep>>>,
    downloaded: i64,
    started: Instant,
    /// ffmpeg has exited: one more read, then the end.
    final_pass: bool,
}

impl AsyncRead for ProgressiveReader {
    fn poll_read(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        loop {
            if let Some(delay) = &mut this.delay {
                ready!(delay.as_mut().poll(context));
                this.delay = None;
            }
            let before = buffer.filled().len();
            ready!(Pin::new(&mut this.file).poll_read(context, buffer))?;
            let read = buffer.filled().len() - before;
            if read > 0 {
                this.downloaded += i64::try_from(read).unwrap_or(i64::MAX);
                if let Some(job) = &this.job {
                    job.record_bytes_downloaded(this.downloaded);
                }
                return Poll::Ready(Ok(()));
            }
            if this.final_pass {
                return Poll::Ready(Ok(()));
            }
            let finished = match &this.job {
                Some(job) => job.has_exited(),
                None => this.started.elapsed() >= UNWATCHED_TIMEOUT,
            };
            if finished {
                // Bytes written just before the exit are read once more.
                this.final_pass = true;
                continue;
            }
            this.delay = Some(Box::pin(tokio::time::sleep(READ_POLL)));
        }
    }
}

impl Drop for ProgressiveReader {
    fn drop(&mut self) {
        if let Some(job) = &self.job {
            self.manager.end_request(job);
        }
    }
}
