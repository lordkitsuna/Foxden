//! `FfmpegCommand` and `spawn`: ffmpeg started for a job as `TranscodeManager.StartFfMpeg`
//! starts it: standard input and error piped, a log file in the log
//! folder holding the command line and every stderr line, progress read
//! from those lines (`JobLogger`), and the exit recorded.

use std::io;
use std::path::Path;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;
use std::time::Instant;

use foxden_os::Confinement;
use tokio::io::AsyncReadExt;
use tokio::io::AsyncWriteExt;
use tokio::process::Child;
use tokio::process::ChildStderr;
use tokio::process::Command;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::encoder_preset::EncoderPreset;
use crate::encoder_speeds::SpeedLearning;
use crate::ffmpeg_progress::FfmpegProgress;
use crate::transcoding_job;
use crate::transcoding_job::JobIdentity;
use crate::transcoding_job::JobState;
use crate::transcoding_job::TranscodingJob;
use crate::transcoding_job::WorkerInput;

/// Output written before a speed report is trusted (10 s).
const SAMPLE_AFTER_TICKS: i64 = 100_000_000;
/// How long an exited ffmpeg's log may take to be read to its end.
const READER_DRAIN: Duration = Duration::from_secs(2);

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
    /// Where it may read and write (`EncodingJob::confinement`).
    pub confinement: Confinement,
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
    tracing::info!("{} {}", ffmpeg.display(), command.arguments.join(" "));
    let (mut child, log) = start_process(ffmpeg, &command).await?;
    let (exited_sender, exited) = watch::channel(false);
    let (kill, kill_requested) = watch::channel(false);
    let job = Arc::new(TranscodingJob {
        id: Uuid::new_v4().simple().to_string(),
        identity,
        state: Mutex::new(JobState::new(None)),
        stdin: tokio::sync::Mutex::new(
            child
                .stdin
                .take()
                .map(|stdin| WorkerInput {
                    chunk_first: 0,
                    stdin,
                })
                .into_iter()
                .collect(),
        ),
        exited,
        kill,
        learning,
        playback_steps,
        started: Instant::now(),
    });
    let reader = child
        .stderr
        .take()
        .map(|stderr| tokio::spawn(read_log(Arc::clone(&job), stderr, log, command)));
    tokio::spawn(wait_exit(
        child,
        reader,
        Arc::clone(&job),
        exited_sender,
        kill_requested,
    ));
    Ok(job)
}

/// Writes the command line at the top of `command`'s log and starts
/// ffmpeg, its stdin and stderr piped, killed if the child is dropped.
///
/// # Errors
/// The log file cannot be written or ffmpeg cannot start.
pub(crate) async fn start_process(
    ffmpeg: &Path,
    command: &FfmpegCommand,
) -> io::Result<(Child, tokio::fs::File)> {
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
    let child = command.confinement.spawn(&mut process)?;
    Ok((child, log))
}

/// Waits for `child` to exit, killing it first once `kill_requested`
/// says so (or its sender is gone: a dropped job kills ffmpeg too); its
/// exit code.
pub(crate) async fn wait_or_kill(
    child: &mut Child,
    kill_requested: &mut watch::Receiver<bool>,
) -> Option<i32> {
    let status = tokio::select! {
        status = child.wait() => status,
        () = async {
            let _ = kill_requested.wait_for(|kill| *kill).await;
        } => {
            let _ = child.start_kill();
            child.wait().await
        }
    };
    status.ok().and_then(|status| status.code())
}

/// Waits for ffmpeg to exit (or kills it when asked), then records the
/// exit as `OnFfMpegProcessExited` does. The speed is learned once
/// `reader` has read the last of stderr: the final progress lines may
/// still be on their way when the process is gone.
async fn wait_exit(
    mut child: Child,
    reader: Option<JoinHandle<()>>,
    job: Arc<TranscodingJob>,
    exited: watch::Sender<bool>,
    mut kill_requested: watch::Receiver<bool>,
) {
    let code = wait_or_kill(&mut child, &mut kill_requested).await;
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
    if let Some(reader) = reader {
        // Its stderr closes with the process; a child it left holding
        // the pipe must not hold the job up.
        let _ = tokio::time::timeout(READER_DRAIN, reader).await;
    }
    let _ = exited.send(true);
}

/// Copies ffmpeg's stderr into the log, line by line (`\r` ends a line
/// too, as `StreamReader.ReadLine` reads it), recording the progress; at
/// its end, the encode's speed is learned. That is done here, not when
/// ffmpeg exits: a fast encode reports its trusted speed only in its last
/// lines, which a busy host may read after `READER_DRAIN` has passed.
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
    let sample = job.lock().speed_sample;
    if let (Some(learning), Some(speed)) = (job.learning.clone(), sample) {
        tracing::debug!(?learning.key, speed, "learned an encode speed");
        let _ =
            tokio::task::spawn_blocking(move || learning.store.record(learning.key, speed)).await;
    }
}
