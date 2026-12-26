//! `TranscodingJob`: one running ffmpeg (Jellyfin's `TranscodingJob`):
//! what it writes, whose playback it serves, its progress, and the state
//! the manager's ping and kill timers work on.

use std::collections::VecDeque;
use std::io;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::time::Duration;
use std::time::Instant;
use std::time::SystemTime;

use foxden_core::ItemId;
use foxden_core::ticks;
use tokio::io::AsyncWriteExt;
use tokio::process::ChildStdin;
use tokio::sync::watch;
use uuid::Uuid;

use crate::encoder_preset::EncoderPreset;
use crate::encoder_speeds::SpeedLearning;
use crate::ffmpeg_binary::PauseKeys;
use crate::ffmpeg_progress::FfmpegProgress;
use crate::playback_steps::RunningEncode;
use crate::segment_workers::ChunkStatus;
use crate::segment_workers::ParallelState;
use crate::transcoding_throttler::ThrottleInputs;

/// Positions kept for `recent_speed`.
const RECENT_SPAN: Duration = Duration::from_secs(10);
/// The least wall time a recent speed is measured over.
const RECENT_SPAN_MINIMUM: Duration = Duration::from_secs(3);

/// How long `stop` waits after `q` before killing ffmpeg.
const QUIT_GRACE: Duration = Duration::from_secs(5);

/// `TranscodingJobType` (DASH is gone from Jellyfin 10.11).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TranscodingJobKind {
    Progressive,
    Hls,
}

/// Who the job serves and what it writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobIdentity {
    pub kind: TranscodingJobKind,
    /// The output file (for HLS the playlist; its segments share its
    /// name).
    pub path: PathBuf,
    pub play_session_id: Option<String>,
    pub device_id: Option<String>,
    pub live_stream_id: Option<String>,
    /// The user the job streams for (`None` for API keys).
    pub user_id: Option<Uuid>,
    /// The item it plays.
    pub item_id: ItemId,
}

/// The kill timer (`_killTimer`): `created` from its first start until
/// disposed (a stopped timer stays created, so `ChangeKillTimerIfStarted`
/// restarts it); each start, change or stop takes a new `generation`, so
/// a sleeping timer task sees whether it is still the current one.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct KillTimer {
    pub created: bool,
    pub generation: u64,
}

/// The throttler's hold on ffmpeg.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct ThrottleState {
    /// Set when a throttler runs.
    pub keys: Option<PauseKeys>,
    pub paused: bool,
    /// Paused at least once (its later speed reports count the pauses).
    pub ever_paused: bool,
    /// The job is being stopped: throttler and cleaner end.
    pub stopped: bool,
}

/// What changes while the job runs.
#[derive(Debug, Clone)]
pub(crate) struct JobState {
    pub active_requests: i32,
    pub last_ping: Instant,
    pub ping_timeout: Duration,
    pub user_paused: bool,
    pub exit_code: Option<i32>,
    pub progress: FfmpegProgress,
    /// ffmpeg's speed once 10 s of output are written, before any pause.
    pub speed_sample: Option<f32>,
    /// Output position by wall time over the last seconds, since the last
    /// pause (`recent_speed`).
    pub recent_positions: VecDeque<(Instant, i64)>,
    /// How far the client's downloads have reached (HLS segments).
    pub download_position_ticks: Option<i64>,
    /// What a progressive client has read.
    pub bytes_downloaded: i64,
    pub throttle: ThrottleState,
    pub timer: KillTimer,
    /// The chunks of a segment-parallel job (none for one ffmpeg).
    pub parallel: Option<ParallelState>,
    /// The newest HLS segment known written by this job (one ffmpeg):
    /// the segment routes move it on by looking for the next file, so a
    /// request need not list the transcode folder.
    pub newest_segment: Option<i32>,
    /// When the job started, by the clock file times are kept in: a file
    /// older than this is one an earlier job left.
    pub started_at: SystemTime,
}

impl JobState {
    /// A job just started, with one request counted.
    pub(crate) fn new(parallel: Option<ParallelState>) -> Self {
        Self {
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
            parallel,
            newest_segment: None,
            started_at: SystemTime::now(),
        }
    }
}

/// A worker's standard input (one for a single ffmpeg).
#[derive(Debug)]
pub(crate) struct WorkerInput {
    /// The first segment of the worker's chunk (0 for a single ffmpeg).
    pub chunk_first: i32,
    pub stdin: ChildStdin,
}

/// A running (or finished) ffmpeg.
#[derive(Debug)]
pub struct TranscodingJob {
    /// A GUID in `N` form.
    pub id: String,
    pub identity: JobIdentity,
    pub(crate) state: Mutex<JobState>,
    pub(crate) stdin: tokio::sync::Mutex<Vec<WorkerInput>>,
    /// True once ffmpeg has exited.
    pub(crate) exited: watch::Receiver<bool>,
    /// Asks the process task to kill ffmpeg.
    pub(crate) kill: watch::Sender<bool>,
    /// Where the speed of this encode is learned (software x264/x265).
    pub(crate) learning: Option<SpeedLearning>,
    /// Jellyfin's preset for the encode when its preset may change during
    /// playback (ADR 0025).
    pub(crate) playback_steps: Option<EncoderPreset>,
    pub(crate) started: Instant,
}

impl TranscodingJob {
    pub(crate) fn lock(&self) -> MutexGuard<'_, JobState> {
        self.state
            .lock()
            .expect("no code panics while holding a job's state")
    }

    /// `HasExited`.
    #[must_use]
    pub fn has_exited(&self) -> bool {
        *self.exited.borrow()
    }

    /// The exit code once ffmpeg has exited (`None` while it runs or when
    /// it was killed by a signal).
    #[must_use]
    pub fn exit_code(&self) -> Option<i32> {
        self.lock().exit_code
    }

    /// The last progress ffmpeg reported.
    #[must_use]
    pub fn progress(&self) -> FfmpegProgress {
        self.lock().progress
    }

    /// Whether the user paused playback (from the last ping).
    #[must_use]
    pub fn user_paused(&self) -> bool {
        self.lock().user_paused
    }

    /// The requests being answered from this job.
    #[must_use]
    pub fn active_requests(&self) -> i32 {
        self.lock().active_requests
    }

    /// Records where the client's downloads have reached
    /// (`DownloadPositionTicks`, set by the HLS segment routes).
    pub fn set_download_position(&self, ticks: i64) {
        self.lock().download_position_ticks = Some(ticks);
    }

    /// The download position recorded last.
    #[must_use]
    pub fn download_position_ticks(&self) -> Option<i64> {
        self.lock().download_position_ticks
    }

    /// Records the bytes a progressive client has read so far
    /// (`BytesDownloaded`, never moving back).
    pub fn record_bytes_downloaded(&self, total: i64) {
        let mut state = self.lock();
        state.bytes_downloaded = state.bytes_downloaded.max(total);
    }

    /// What a preset change during playback goes by: none unless the job
    /// is a software encode whose preset may change.
    #[must_use]
    pub fn running_encode(&self) -> Option<RunningEncode> {
        let default = self.playback_steps?;
        let key = self.learning.as_ref()?.key.clone();
        let state = self.lock();
        Some(RunningEncode {
            key,
            default,
            running_for: self.started.elapsed(),
            recent_speed: recent_speed(&state.recent_positions),
            speed_sample: state.speed_sample,
            throttled: state.throttle.ever_paused,
        })
    }

    /// Whether segment-parallel workers run this job (ADR 0024).
    #[must_use]
    pub fn is_parallel(&self) -> bool {
        self.lock().parallel.is_some()
    }

    /// For a segment-parallel job, the chunk holding segment `index`, if
    /// a worker has taken it.
    #[must_use]
    pub fn chunk_status(&self, index: i32) -> Option<ChunkStatus> {
        let state = self.lock();
        let parallel = state.parallel.as_ref()?;
        parallel
            .chunks
            .iter()
            .find(|chunk| (chunk.first..chunk.end).contains(&index))
            .copied()
    }

    /// For a segment-parallel job, the first segment not known complete
    /// (every one before it is).
    #[must_use]
    pub fn parallel_frontier(&self) -> Option<i32> {
        self.lock()
            .parallel
            .as_ref()
            .map(|parallel| parallel.frontier)
    }

    /// The newest HLS segment recorded as written (`record_newest_segment`).
    #[must_use]
    pub fn newest_segment(&self) -> Option<i32> {
        self.lock().newest_segment
    }

    /// Records that segment `index` is written; the newest never moves
    /// back (a restart is another job).
    pub fn record_newest_segment(&self, index: i32) {
        let mut state = self.lock();
        state.newest_segment = Some(state.newest_segment.map_or(index, |known| known.max(index)));
    }

    /// When the job started, by the wall clock (file times compare with
    /// it).
    #[must_use]
    pub fn started_at(&self) -> SystemTime {
        self.lock().started_at
    }

    /// Whether the throttler has paused ffmpeg.
    #[must_use]
    pub fn throttle_paused(&self) -> bool {
        self.lock().throttle.paused
    }

    pub(crate) fn pacing_stopped(&self) -> bool {
        self.lock().throttle.stopped
    }

    pub(crate) fn throttle_inputs(&self) -> ThrottleInputs {
        let state = self.lock();
        ThrottleInputs {
            transcoding_position_ticks: state.progress.position_ticks.unwrap_or(0),
            download_position_ticks: state.download_position_ticks.unwrap_or(0),
            bytes_downloaded: state.bytes_downloaded,
            bytes_transcoded: state.progress.bytes_transcoded,
        }
    }

    /// Writes `keys` to ffmpeg's standard input (`q`, `p`, `u`).
    ///
    /// # Errors
    /// The pipe is closed.
    pub async fn send_keys(&self, keys: &str) -> io::Result<()> {
        let mut stdin = self.stdin.lock().await;
        write_keys(&mut stdin, keys).await
    }

    /// `PauseTranscoding`: the pause key, unless paused or stopping.
    pub(crate) async fn pause_for_throttle(&self) {
        let mut stdin = self.stdin.lock().await;
        let keys = {
            let state = self.lock();
            if state.throttle.paused || state.throttle.stopped {
                return;
            }
            state.throttle.keys
        };
        let Some(keys) = keys else {
            return;
        };
        tracing::debug!(key = keys.pause, "sending pause command to ffmpeg");
        match write_keys(&mut stdin, keys.pause).await {
            Ok(()) => {
                let mut state = self.lock();
                state.throttle.paused = true;
                state.throttle.ever_paused = true;
                state.recent_positions.clear();
            }
            Err(error) => tracing::error!(%error, "error pausing transcoding"),
        }
    }

    /// `UnpauseTranscoding`: the resume key, when the throttler paused
    /// ffmpeg (segment requests resume it).
    pub async fn resume_from_throttle(&self) {
        let mut stdin = self.stdin.lock().await;
        let keys = {
            let state = self.lock();
            if !state.throttle.paused {
                return;
            }
            state.throttle.keys
        };
        let Some(keys) = keys else {
            return;
        };
        tracing::debug!("sending resume command to ffmpeg");
        match write_keys(&mut stdin, keys.resume).await {
            Ok(()) => self.lock().throttle.paused = false,
            Err(error) => tracing::error!(%error, "error resuming transcoding"),
        }
    }

    /// Waits until ffmpeg has exited.
    pub async fn wait_exit(&self) {
        let mut exited = self.exited.clone();
        let _ = exited.wait_for(|done| *done).await;
    }

    /// `Stop`: ends the throttler (resuming ffmpeg) and the segment
    /// cleaner, then `q` on standard input and a kill when ffmpeg has not
    /// quit within five seconds.
    pub async fn stop(&self) {
        self.lock().throttle.stopped = true;
        self.resume_from_throttle().await;
        if self.has_exited() {
            return;
        }
        tracing::info!(path = %self.identity.path.display(), "stopping ffmpeg with q");
        let quit = self.send_keys("q\n").await;
        let quit_in_time = quit.is_ok()
            && tokio::time::timeout(QUIT_GRACE, self.wait_exit())
                .await
                .is_ok();
        if !quit_in_time {
            tracing::info!(path = %self.identity.path.display(), "killing ffmpeg");
            let _ = self.kill.send(true);
            self.wait_exit().await;
        }
    }

    /// Ends the throttler and the segment cleaner and kills ffmpeg at
    /// once: for a job another replaces (a seek's restart), whose last
    /// segment the new one writes again, so `q`'s tidy end is not worth
    /// waiting up to five seconds for.
    pub async fn kill_now(&self) {
        self.lock().throttle.stopped = true;
        if self.has_exited() {
            return;
        }
        tracing::info!(path = %self.identity.path.display(), "killing ffmpeg for a restart");
        let _ = self.kill.send(true);
        self.wait_exit().await;
    }
}

/// Output seconds per wall second over the recorded positions, once they
/// span `RECENT_SPAN_MINIMUM`.
fn recent_speed(positions: &VecDeque<(Instant, i64)>) -> Option<f32> {
    let (first_time, first_ticks) = positions.front()?;
    let (last_time, last_ticks) = positions.back()?;
    let wall = last_time.duration_since(*first_time);
    if wall < RECENT_SPAN_MINIMUM {
        return None;
    }
    let output = ticks::to_seconds(last_ticks - first_ticks);
    #[expect(clippy::cast_possible_truncation, reason = "a speed is small")]
    let speed = (output / wall.as_secs_f64()) as f32;
    Some(speed)
}

/// Records ffmpeg's output position now, keeping `RECENT_SPAN` of them.
pub(crate) fn record_position(positions: &mut VecDeque<(Instant, i64)>, ticks: i64) {
    let now = Instant::now();
    positions.push_back((now, ticks));
    while positions
        .front()
        .is_some_and(|(time, _)| now.duration_since(*time) > RECENT_SPAN)
    {
        positions.pop_front();
    }
}

/// Writes `keys` to every worker; the last error, if any (a closed pipe
/// when none runs).
async fn write_keys(inputs: &mut [WorkerInput], keys: &str) -> io::Result<()> {
    if inputs.is_empty() {
        return Err(io::Error::from(io::ErrorKind::BrokenPipe));
    }
    let mut result = Ok(());
    for input in inputs {
        let written = async {
            input.stdin.write_all(keys.as_bytes()).await?;
            input.stdin.flush().await
        };
        if let Err(error) = written.await {
            result = Err(error);
        }
    }
    result
}
