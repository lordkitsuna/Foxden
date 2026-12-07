//! `FfmpegCommand` and `spawn`: ffmpeg started for a job as `TranscodeManager.StartFfMpeg`
//! starts it: standard input and error piped, a log file in the log
//! folder holding the command line and every stderr line, progress read
//! from those lines (`JobLogger`), and the exit recorded.

use std::collections::VecDeque;
use std::io;
use std::path::Path;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;
use std::time::Instant;

use tokio::io::AsyncReadExt;
use tokio::io::AsyncWriteExt;
use tokio::process::Child;
use tokio::process::ChildStderr;
use tokio::process::Command;
use tokio::sync::watch;
use uuid::Uuid;

use crate::encoder_speeds::SpeedLearning;
use crate::ffmpeg_progress::FfmpegProgress;
use crate::transcoding_job;
use crate::transcoding_job::JobIdentity;
use crate::transcoding_job::JobState;
use crate::transcoding_job::KillTimer;
use crate::transcoding_job::ThrottleState;
use crate::transcoding_job::TranscodingJob;
use crate::video_arguments::EncoderPreset;

/// Output written before a speed report is trusted (10 s).
const SAMPLE_AFTER_TICKS: i64 = 100_000_000;

/// How a job's ffmpeg runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FfmpegCommand {
    pub arguments: Vec<String>,
    pub working_directory: Option<PathBuf>,
    /// `<log folder>/<prefix><time>_<media source>_<8 hex>.log`.
    pub log_file: PathBuf,
    /// For the progress percentage (`RunTimeTicks`, `StartTimeTicks`).
    pub runtime_ticks: Option<i64>,
    pub start_ticks: Option<i64>,
}

/// Starts `ffmpeg` for `identity`.
///
/// # Errors
/// The log file cannot be created or ffmpeg cannot start.
pub(crate) async fn spawn(
    ffmpeg: &Path,
    identity: JobIdentity,
    command: FfmpegCommand,
    learning: Option<SpeedLearning>,
    playback_steps: Option<EncoderPreset>,
) -> io::Result<Arc<TranscodingJob>> {
    let mut log = tokio::fs::File::create(&command.log_file).await?;
    let line = format!("{} {}\n\n", ffmpeg.display(), command.arguments.join(" "));
    log.write_all(line.as_bytes()).await?;
    let mut process = Command::new(ffmpeg);
    process
        .args(&command.arguments)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(directory) = &command.working_directory {
        process.current_dir(directory);
    }
    tracing::info!("{} {}", ffmpeg.display(), command.arguments.join(" "));
    let mut child = process.spawn()?;
    let (exited_sender, exited) = watch::channel(false);
    let (kill, kill_requested) = watch::channel(false);
    let job = Arc::new(TranscodingJob {
        id: Uuid::new_v4().simple().to_string(),
        identity,
        state: Mutex::new(JobState {
            active_requests: 1,
            last_ping: Instant::now(),
            ping_timeout: Duration::ZERO,
            user_paused: false,
            exit_code: None,
            progress: FfmpegProgress::default(),
            speed_sample: None,
            recent_positions: VecDeque::new(),
            download_position_ticks: None,
            bytes_downloaded: 0,
            throttle: ThrottleState::default(),
            timer: KillTimer::default(),
        }),
        stdin: tokio::sync::Mutex::new(child.stdin.take()),
        exited,
        kill,
        learning,
        playback_steps,
        started: Instant::now(),
    });
    if let Some(stderr) = child.stderr.take() {
        tokio::spawn(read_log(Arc::clone(&job), stderr, log, command));
    }
    tokio::spawn(wait_exit(
        child,
        Arc::clone(&job),
        exited_sender,
        kill_requested,
    ));
    Ok(job)
}

/// Waits for ffmpeg to exit (or kills it when asked), then records the
/// exit as `OnFfMpegProcessExited` does.
async fn wait_exit(
    mut child: Child,
    job: Arc<TranscodingJob>,
    exited: watch::Sender<bool>,
    mut kill_requested: watch::Receiver<bool>,
) {
    let status = tokio::select! {
        status = child.wait() => status,
        () = async {
            // A dropped job (no sender left) kills ffmpeg too.
            let _ = kill_requested.wait_for(|kill| *kill).await;
        } => {
            let _ = child.start_kill();
            child.wait().await
        }
    };
    let code = status.ok().and_then(|status| status.code());
    match code {
        Some(0) => tracing::info!("FFmpeg exited with code 0"),
        other => tracing::error!(code = ?other, "FFmpeg exited with an error"),
    }
    {
        // `OnFfMpegProcessExited` disposes the job and its timer.
        let mut state = job.lock();
        state.exit_code = code;
        state.timer.created = false;
        state.timer.generation += 1;
    }
    let sample = job.lock().speed_sample;
    if let (Some(learning), Some(speed)) = (job.learning.clone(), sample) {
        tracing::debug!(?learning.key, speed, "learned an encode speed");
        let _ =
            tokio::task::spawn_blocking(move || learning.store.record(learning.key, speed)).await;
    }
    let _ = exited.send(true);
}

/// Copies ffmpeg's stderr into the log, line by line (`\r` ends a line
/// too, as `StreamReader.ReadLine` reads it), recording the progress.
async fn read_log(
    job: Arc<TranscodingJob>,
    mut stderr: ChildStderr,
    mut log: tokio::fs::File,
    command: FfmpegCommand,
) {
    let mut buffer = [0_u8; 8192];
    let mut line = Vec::new();
    loop {
        let read = match stderr.read(&mut buffer).await {
            Ok(0) | Err(_) => break,
            Ok(read) => read,
        };
        for byte in &buffer[..read] {
            if matches!(byte, b'\r' | b'\n') {
                if !line.is_empty() {
                    let text = String::from_utf8_lossy(&line).into_owned();
                    let parsed =
                        FfmpegProgress::parse(&text, command.runtime_ticks, command.start_ticks);
                    if let Some(progress) = parsed {
                        let mut state = job.lock();
                        state.progress = progress;
                        if let Some(ticks) = progress.position_ticks
                            && !state.throttle.paused
                        {
                            transcoding_job::record_position(&mut state.recent_positions, ticks);
                        }
                        let written =
                            progress.position_ticks.unwrap_or(0) - command.start_ticks.unwrap_or(0);
                        if written >= SAMPLE_AFTER_TICKS
                            && !state.throttle.ever_paused
                            && progress.speed.is_some()
                        {
                            state.speed_sample = progress.speed;
                        }
                    }
                    let _ = log.write_all(format!("\n{text}").as_bytes()).await;
                    line.clear();
                }
            } else {
                line.push(*byte);
            }
        }
    }
    let _ = log.flush().await;
}
