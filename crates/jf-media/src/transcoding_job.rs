//! `TranscodingJob`: one running ffmpeg (Jellyfin's `TranscodingJob`):
//! what it writes, whose playback it serves, its progress, and the state
//! the manager's ping and kill timers work on.

use std::io;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::time::Duration;
use std::time::Instant;

use tokio::io::AsyncWriteExt;
use tokio::process::ChildStdin;
use tokio::sync::watch;

use crate::ffmpeg_progress::FfmpegProgress;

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

/// What changes while the job runs.
#[derive(Debug, Clone)]
pub(crate) struct JobState {
    pub active_requests: i32,
    pub last_ping: Instant,
    pub ping_timeout: Duration,
    pub user_paused: bool,
    pub exit_code: Option<i32>,
    pub progress: FfmpegProgress,
    pub timer: KillTimer,
}

/// A running (or finished) ffmpeg.
#[derive(Debug)]
pub struct TranscodingJob {
    /// A GUID in `N` form.
    pub id: String,
    pub identity: JobIdentity,
    pub(crate) state: Mutex<JobState>,
    pub(crate) stdin: tokio::sync::Mutex<Option<ChildStdin>>,
    /// True once ffmpeg has exited.
    pub(crate) exited: watch::Receiver<bool>,
    /// Asks the process task to kill ffmpeg.
    pub(crate) kill: watch::Sender<bool>,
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

    /// Writes `keys` to ffmpeg's standard input (`q`, `p`, `u`).
    ///
    /// # Errors
    /// The pipe is closed.
    pub async fn send_keys(&self, keys: &str) -> io::Result<()> {
        let mut stdin = self.stdin.lock().await;
        match stdin.as_mut() {
            Some(pipe) => {
                pipe.write_all(keys.as_bytes()).await?;
                pipe.flush().await
            }
            None => Err(io::Error::from(io::ErrorKind::BrokenPipe)),
        }
    }

    /// Waits until ffmpeg has exited.
    pub async fn wait_exit(&self) {
        let mut exited = self.exited.clone();
        let _ = exited.wait_for(|done| *done).await;
    }

    /// `Stop`: `q` on standard input, then a kill when ffmpeg has not quit
    /// within five seconds.
    pub async fn stop(&self) {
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
}
