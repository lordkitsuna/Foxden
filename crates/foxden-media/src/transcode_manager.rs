//! `TranscodeManager`: the running ffmpeg jobs (Jellyfin's
//! `TranscodeManager`): starting one and waiting for its output, finding
//! one by play session or output path, the active requests and pings that
//! keep it alive, the kill timer, the throttler and segment cleaner, and
//! killing it with its files. Jobs whose ffmpeg runs are capped server
//! wide (our own; Jellyfin has no cap): one past it is refused.

use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::io;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::time::Duration;
use std::time::Instant;

use chrono::Local;
use tokio::sync::Semaphore;
use uuid::Uuid;

use crate::cpu_cores;
use crate::encoder_preset::EncoderPreset;
use crate::encoder_speeds::SpeedLearning;
use crate::ffmpeg_binary::FfmpegBinary;
use crate::ffmpeg_command;
use crate::ffmpeg_command::FfmpegCommand;
use crate::job_pacing::JobPacing;
use crate::job_pacing::PacingSource;
use crate::segment_cleaner::SegmentCleaner;
use crate::segment_workers;
use crate::segment_workers::ParallelPlan;
use crate::transcoding_job::JobIdentity;
use crate::transcoding_job::TranscodingJob;
use crate::transcoding_job::TranscodingJobKind;
use crate::transcoding_throttler::TranscodingThrottler;

/// How often `start` looks for the output file.
const OUTPUT_POLL: Duration = Duration::from_millis(100);
/// Output that ends the settle wait early: past the container's header,
/// so the encoder has turned out media (2026-12-25 audit, P3#13).
const SETTLED_BYTES: u64 = 256 * 1024;
/// Attempts at deleting a killed job's files.
const DELETE_ATTEMPTS: u32 = 10;
/// The wait between attempts.
const DELETE_RETRY: Duration = Duration::from_millis(500);
/// How long a start waits for a running ffmpeg to end when the cap is
/// reached: a seek's restart frees its old job's place just before.
const ENCODE_SLOT_WAIT: Duration = Duration::from_secs(2);
/// The fewest ffmpeg jobs the cap allows, whatever the host.
const MIN_ENCODE_LIMIT: usize = 4;

/// The manager's waits; Jellyfin's values by default, shorter in tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TranscodeTimings {
    /// A progressive job's ping timeout (10 s).
    pub progressive_ping: Duration,
    /// An HLS job's ping timeout (60 s).
    pub hls_ping: Duration,
    /// Before a killed job's files are deleted (1.5 s).
    pub delete_delay: Duration,
    /// Between throttler checks (5 s).
    pub throttle_interval: Duration,
    /// Between segment cleanings (20 s).
    pub segment_clean_interval: Duration,
    /// Before old segments are deleted (1.5 s).
    pub segment_delete_delay: Duration,
}

impl Default for TranscodeTimings {
    fn default() -> Self {
        Self {
            progressive_ping: Duration::from_secs(10),
            hls_ping: Duration::from_secs(60),
            delete_delay: Duration::from_millis(1500),
            throttle_interval: Duration::from_secs(5),
            segment_clean_interval: Duration::from_secs(20),
            segment_delete_delay: Duration::from_millis(1500),
        }
    }
}

/// A job to start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobStart {
    pub identity: JobIdentity,
    pub command: FfmpegCommand,
    /// The file whose appearance means the output is ready (`WaitForPath`,
    /// else the output path).
    pub wait_for: Option<PathBuf>,
    /// A further wait once it has appeared, so an ffmpeg that fails at
    /// once fails the request (progressive video: at most 1 s, Jellyfin's
    /// fixed wait; it ends once the output holds `SETTLED_BYTES`).
    pub settle: Duration,
    /// Throttling and segment cleaning (`JobPacing::for_stream`).
    pub pacing: JobPacing,
    /// Where the encode's speed is learned (ADR 0025).
    pub learning: Option<SpeedLearning>,
    /// Jellyfin's preset for the encode when its preset may change during
    /// playback (HLS VOD software encodes, ADR 0025).
    pub playback_steps: Option<EncoderPreset>,
    /// Segment-parallel workers in place of `command` (ADR 0024).
    pub parallel: Option<ParallelPlan>,
}

/// Why a job did not start.
#[derive(Debug, thiserror::Error)]
pub enum TranscodeError {
    #[error("cannot start FFmpeg: {0}")]
    Spawn(#[from] io::Error),
    #[error("FFmpeg exited with code {code:?}")]
    Exited { code: Option<i32> },
    /// The server runs as many ffmpeg jobs as it allows.
    #[error("the server runs {limit} FFmpeg jobs, its most at once")]
    Busy { limit: usize },
}

/// Ends the request a job counts for its starter when the starter is
/// dropped before `TranscodeManager::start` returned it.
struct WaitingStart {
    manager: Arc<TranscodeManager>,
    job: Option<Arc<TranscodingJob>>,
}

impl Drop for WaitingStart {
    fn drop(&mut self) {
        // The timer is a task: only within a runtime (a dropped request
        // always is).
        if let Some(job) = self.job.take()
            && tokio::runtime::Handle::try_current().is_ok()
        {
            self.manager.end_request(&job);
        }
    }
}

/// Stops `job` and handles its files on a task of its own.
fn spawn_stop(
    job: Arc<TranscodingJob>,
    files: JobFiles,
    delay: Duration,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move { stop_and_delete(&job, files, delay).await })
}

/// What a kill does with the job's output (`deleteFiles`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobFiles {
    /// The playback ends: ffmpeg is asked to quit, then its files go.
    Delete,
    /// As `Delete`, but the kill returns once ffmpeg has quit: the files
    /// go after `delete_delay` (1.5 s) on a task of their own, as in
    /// Jellyfin, whose `DELETE /Videos/ActiveEncodings` answers before.
    DeleteLater,
    /// Another job takes over the files (a seek's restart, a preset
    /// change): ffmpeg is killed at once and the files stay.
    Keep,
}

/// Why a job's kill timer is (re)started (`isProgressCheckIn`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PingCause {
    /// A playback report or ping.
    CheckIn,
    /// The job's last request finished.
    RequestsEnded,
}

/// The running jobs.
pub struct TranscodeManager {
    timings: TranscodeTimings,
    /// The throttling and segment deletion settings.
    settings: PacingSource,
    jobs: Mutex<Vec<Arc<TranscodingJob>>>,
    /// `LockAsync`'s locks, by output path.
    locks: Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>,
    /// A permit per job whose ffmpeg runs (the server-wide cap).
    encode_slots: Arc<Semaphore>,
    /// The cap: permits in all.
    encode_limit: usize,
}

impl fmt::Debug for TranscodeManager {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TranscodeManager")
            .field("timings", &self.timings)
            .field("jobs", &self.jobs)
            .field("encode_limit", &self.encode_limit)
            .finish_non_exhaustive()
    }
}

impl TranscodeManager {
    /// A manager with Jellyfin's timeouts, reading pacing settings from
    /// `settings`.
    #[must_use]
    pub fn new(settings: PacingSource) -> Self {
        Self::new_with_timings(settings, TranscodeTimings::default())
    }

    /// A manager with other waits (tests).
    #[must_use]
    pub fn new_with_timings(settings: PacingSource, timings: TranscodeTimings) -> Self {
        let encode_limit = default_encode_limit();
        Self {
            timings,
            settings,
            jobs: Mutex::default(),
            locks: Mutex::default(),
            encode_slots: Arc::new(Semaphore::new(encode_limit)),
            encode_limit,
        }
    }

    /// The manager running at most `limit` ffmpeg jobs at once (at least
    /// one).
    #[must_use]
    pub fn with_encode_limit(mut self, limit: usize) -> Self {
        let limit = limit.max(1);
        self.encode_slots = Arc::new(Semaphore::new(limit));
        self.encode_limit = limit;
        self
    }

    /// How many ffmpeg jobs may run at once.
    #[must_use]
    pub fn encode_limit(&self) -> usize {
        self.encode_limit
    }

    fn lock_table(&self) -> MutexGuard<'_, HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>> {
        self.locks
            .lock()
            .expect("no code panics while holding the lock table")
    }

    /// `LockAsync`: one request at a time decides whether `path`'s job
    /// starts or restarts.
    pub async fn lock(&self, path: &Path) -> tokio::sync::OwnedMutexGuard<()> {
        let lock = {
            let mut locks = self.lock_table();
            // Forget locks nobody holds or waits for.
            locks.retain(|_, lock| Arc::strong_count(lock) > 1);
            Arc::clone(locks.entry(path.to_path_buf()).or_default())
        };
        lock.lock_owned().await
    }

    fn jobs(&self) -> MutexGuard<'_, Vec<Arc<TranscodingJob>>> {
        self.jobs
            .lock()
            .expect("no code panics while holding the job list")
    }

    /// `StartFfMpeg`: creates the output folder, starts `ffmpeg`, registers
    /// the job (with one active request, the caller's), waits until its
    /// output exists or it has exited, then starts its throttler (when
    /// ffmpeg has pause keys) and segment cleaner as `start.pacing` asks.
    ///
    /// # Errors
    /// The server runs its most ffmpeg jobs already (`Busy`), ffmpeg
    /// cannot start, or it exited with an error before its output was
    /// ready (the job is then killed and its files deleted).
    pub async fn start(
        self: &Arc<Self>,
        ffmpeg: &FfmpegBinary,
        start: JobStart,
    ) -> Result<Arc<TranscodingJob>, TranscodeError> {
        let permit = tokio::time::timeout(
            ENCODE_SLOT_WAIT,
            Arc::clone(&self.encode_slots).acquire_owned(),
        )
        .await
        .ok()
        .and_then(Result::ok)
        .ok_or(TranscodeError::Busy {
            limit: self.encode_limit,
        })?;
        if let Some(directory) = start.identity.path.parent() {
            tokio::fs::create_dir_all(directory).await?;
        }
        let target = start
            .wait_for
            .clone()
            .unwrap_or_else(|| start.identity.path.clone());
        let job = match start.parallel {
            Some(plan) => {
                segment_workers::spawn(&ffmpeg.ffmpeg, start.identity, plan, start.learning).await?
            }
            None => {
                ffmpeg_command::spawn(
                    &ffmpeg.ffmpeg,
                    start.identity,
                    start.command,
                    start.learning,
                    start.playback_steps,
                )
                .await?
            }
        };
        self.jobs().push(Arc::clone(&job));
        // The job holds its place in the cap while its ffmpeg runs.
        let watched = Arc::clone(&job);
        tokio::spawn(async move {
            watched.wait_exit().await;
            drop(permit);
        });
        // The job counts the caller's request; a caller dropped while
        // waiting (a client giving up before the first segment) never
        // ends it, so the guard does, arming the kill timer.
        let mut waiting = WaitingStart {
            manager: Arc::clone(self),
            job: Some(Arc::clone(&job)),
        };
        while !job.has_exited() && !tokio::fs::try_exists(&target).await.unwrap_or(false) {
            tokio::select! {
                () = tokio::time::sleep(OUTPUT_POLL) => {}
                () = job.wait_exit() => {}
            }
        }
        if !job.has_exited() && !start.settle.is_zero() {
            settle(&job, &target, start.settle).await;
        }
        waiting.job = None;
        if job.has_exited() && job.exit_code() != Some(0) {
            let code = job.exit_code();
            self.kill(&job, JobFiles::Delete).await;
            return Err(TranscodeError::Exited { code });
        }
        if !job.has_exited() {
            self.start_pacing(&job, start.pacing, ffmpeg);
        }
        Ok(job)
    }

    /// `StartThrottler` and `StartSegmentCleaner`.
    fn start_pacing(&self, job: &Arc<TranscodingJob>, pacing: JobPacing, ffmpeg: &FfmpegBinary) {
        if pacing.throttle
            && let Some(keys) = ffmpeg.pause_keys()
        {
            job.lock().throttle.keys = Some(keys);
            let throttler = TranscodingThrottler {
                job: Arc::clone(job),
                settings: Arc::clone(&self.settings),
                interval: self.timings.throttle_interval,
            };
            tokio::spawn(throttler.run());
        }
        if let Some(segment_length_seconds) = pacing.segment_length_seconds
            && job.identity.kind == TranscodingJobKind::Hls
        {
            let cleaner = SegmentCleaner {
                job: Arc::clone(job),
                settings: Arc::clone(&self.settings),
                interval: self.timings.segment_clean_interval,
                delete_delay: self.timings.segment_delete_delay,
                segment_length_seconds,
            };
            tokio::spawn(cleaner.run());
        }
    }

    /// `GetTranscodingJob(playSessionId)`.
    #[must_use]
    pub fn job_for_session(&self, play_session_id: &str) -> Option<Arc<TranscodingJob>> {
        self.jobs()
            .iter()
            .find(|job| same_text(job.identity.play_session_id.as_deref(), play_session_id))
            .cloned()
    }

    /// `GetTranscodingJob(path, type)`.
    #[must_use]
    pub fn job_for_path(
        &self,
        path: &Path,
        kind: TranscodingJobKind,
    ) -> Option<Arc<TranscodingJob>> {
        self.jobs()
            .iter()
            .find(|job| job.identity.kind == kind && same_path(&job.identity.path, path))
            .cloned()
    }

    /// `OnTranscodeBeginRequest`: a request reads from the job writing
    /// `path`; a job without a play session (or a progressive one) stops
    /// its kill timer while requests run.
    pub fn begin_request(
        &self,
        path: &Path,
        kind: TranscodingJobKind,
    ) -> Option<Arc<TranscodingJob>> {
        let jobs = self.jobs();
        let job = jobs
            .iter()
            .find(|job| job.identity.kind == kind && same_path(&job.identity.path, path))?;
        let mut state = job.lock();
        state.active_requests += 1;
        if job
            .identity
            .play_session_id
            .as_deref()
            .is_none_or(|id| id.trim().is_empty())
            || kind == TranscodingJobKind::Progressive
        {
            state.timer.generation += 1;
        }
        drop(state);
        Some(Arc::clone(job))
    }

    /// `OnTranscodeEndRequest`: the last request done arms the kill timer.
    pub fn end_request(self: &Arc<Self>, job: &Arc<TranscodingJob>) {
        let idle = {
            let mut state = job.lock();
            state.active_requests -= 1;
            state.active_requests <= 0
        };
        if idle {
            self.ping_timer(job, PingCause::RequestsEnded);
        }
    }

    /// `PingTranscodingJob`: playback of `play_session_id` is still
    /// running (and paused or not).
    pub fn ping(self: &Arc<Self>, play_session_id: &str, user_paused: Option<bool>) {
        let jobs: Vec<Arc<TranscodingJob>> = self
            .jobs()
            .iter()
            .filter(|job| same_text(job.identity.play_session_id.as_deref(), play_session_id))
            .cloned()
            .collect();
        for job in jobs {
            if let Some(paused) = user_paused {
                job.lock().user_paused = paused;
            }
            self.ping_timer(&job, PingCause::CheckIn);
        }
    }

    /// `PingTimer`.
    fn ping_timer(self: &Arc<Self>, job: &Arc<TranscodingJob>, cause: PingCause) {
        if job.has_exited() {
            job.lock().timer.generation += 1;
            return;
        }
        let progressive = job.identity.kind == TranscodingJobKind::Progressive;
        let timeout = if progressive {
            self.timings.progressive_ping
        } else {
            self.timings.hls_ping
        };
        let mut state = job.lock();
        state.ping_timeout = timeout;
        state.last_ping = Instant::now();
        // Progressive playback check-ins only move a started timer.
        if !progressive || cause == PingCause::RequestsEnded || state.timer.created {
            state.timer.created = true;
            state.timer.generation += 1;
            let generation = state.timer.generation;
            drop(state);
            self.arm_kill_timer(job, timeout, generation);
        }
    }

    fn arm_kill_timer(
        self: &Arc<Self>,
        job: &Arc<TranscodingJob>,
        delay: Duration,
        generation: u64,
    ) {
        let manager = Arc::clone(self);
        let job = Arc::clone(job);
        tokio::spawn(async move {
            tokio::time::sleep(delay).await;
            manager.kill_timer_fired(&job, generation).await;
        });
    }

    /// `OnTranscodeKillTimerStopped`: an HLS job pinged within its timeout
    /// gets another full timeout; otherwise it is killed.
    async fn kill_timer_fired(self: &Arc<Self>, job: &Arc<TranscodingJob>, generation: u64) {
        {
            let mut state = job.lock();
            if !state.timer.created || state.timer.generation != generation {
                return;
            }
            if !job.has_exited()
                && job.identity.kind != TranscodingJobKind::Progressive
                && state.last_ping.elapsed() < state.ping_timeout
            {
                state.timer.generation += 1;
                let (timeout, generation) = (state.ping_timeout, state.timer.generation);
                drop(state);
                self.arm_kill_timer(job, timeout, generation);
                return;
            }
        }
        tracing::info!(
            job = %job.id,
            play_session = ?job.identity.play_session_id,
            "transcoding kill timer stopped; killing transcoding"
        );
        self.kill(job, JobFiles::Delete).await;
    }

    /// `KillTranscodingJobs`: stops the jobs of `play_session_id` (when
    /// given) or else of `device_id`. A play session's jobs started for
    /// another device are left alone (stricter than Jellyfin, so another
    /// device cannot stop them).
    pub async fn kill_jobs(&self, device_id: &str, play_session_id: Option<&str>, files: JobFiles) {
        let session = play_session_id.filter(|id| !id.trim().is_empty());
        let chosen = |job: &TranscodingJob| match session {
            Some(session) => {
                same_text(job.identity.play_session_id.as_deref(), session)
                    && job.identity.device_id.as_deref().is_none_or(|job_device| {
                        job_device.trim().is_empty() || job_device.eq_ignore_ascii_case(device_id)
                    })
            }
            None => same_text(job.identity.device_id.as_deref(), device_id),
        };
        self.kill_where(chosen, files).await;
    }

    /// Stops the jobs `chosen` picks (`files` as for `kill_jobs`), each on
    /// a task of its own, and waits for them.
    pub async fn kill_where(&self, chosen: impl Fn(&TranscodingJob) -> bool, files: JobFiles) {
        let jobs: Vec<Arc<TranscodingJob>> = self
            .jobs()
            .iter()
            .filter(|job| chosen(job))
            .cloned()
            .collect();
        // Each stop is its own task: a caller dropped meanwhile (a seek's
        // segment request, often aborted) cannot cut a stop short once
        // the job has left the list, where nothing would find it again.
        let mut stops = Vec::new();
        for job in jobs {
            if self.remove(&job) {
                stops.push(spawn_stop(job, files, self.timings.delete_delay));
            }
        }
        for stop in stops {
            let _ = stop.await;
        }
    }

    /// `KillTranscodingJob`; the stop runs on as its own task when the
    /// caller is dropped.
    async fn kill(&self, job: &Arc<TranscodingJob>, files: JobFiles) {
        if self.remove(job) {
            let _ = spawn_stop(Arc::clone(job), files, self.timings.delete_delay).await;
        }
    }

    /// Takes `job` out of the list and disposes its timer; false when
    /// another kill took it first.
    fn remove(&self, job: &Arc<TranscodingJob>) -> bool {
        {
            let mut state = job.lock();
            state.timer.created = false;
            state.timer.generation += 1;
        }
        let mut jobs = self.jobs();
        let before = jobs.len();
        jobs.retain(|listed| !Arc::ptr_eq(listed, job));
        jobs.len() != before
    }

    /// The jobs (for tests and the dashboard).
    #[must_use]
    pub fn active_jobs(&self) -> Vec<Arc<TranscodingJob>> {
        self.jobs().clone()
    }

    /// The encodes sharing the CPU: jobs whose ffmpeg still runs. A job
    /// whose ffmpeg has ended stays listed until its client stops (its
    /// files are still served, as in Jellyfin) but encodes no more.
    #[must_use]
    pub fn running_encodes(&self) -> usize {
        self.jobs().iter().filter(|job| !job.has_exited()).count()
    }
}

async fn stop_and_delete(job: &TranscodingJob, files: JobFiles, delay: Duration) {
    match files {
        JobFiles::Delete => {
            job.stop().await;
            delete_partial_stream_files(&job.identity.path, job.identity.kind, delay).await;
        }
        JobFiles::DeleteLater => {
            job.stop().await;
            let path = job.identity.path.clone();
            let kind = job.identity.kind;
            tokio::spawn(async move { delete_partial_stream_files(&path, kind, delay).await });
        }
        JobFiles::Keep => job.kill_now().await,
    }
}

/// The cap on ffmpeg jobs for this host: two per logical core, and never
/// below `MIN_ENCODE_LIMIT` (remuxes cost little; hardware encodes leave
/// the cores free).
#[must_use]
pub fn default_encode_limit() -> usize {
    cpu_cores::logical().saturating_mul(2).max(MIN_ENCODE_LIMIT)
}

/// `DeletePartialStreamFiles`: after `delay`, the output file
/// (progressive) or every file beside the playlist whose path contains
/// its name (HLS), retried on errors.
async fn delete_partial_stream_files(path: &Path, kind: TranscodingJobKind, delay: Duration) {
    tracing::info!(path = %path.display(), "deleting partial stream file(s)");
    let mut wait = delay;
    for _ in 0..DELETE_ATTEMPTS {
        tokio::time::sleep(wait).await;
        let path = path.to_path_buf();
        let deleted = tokio::task::spawn_blocking(move || match kind {
            TranscodingJobKind::Progressive => delete_progressive(&path),
            TranscodingJobKind::Hls => delete_hls(&path),
        })
        .await;
        match deleted {
            Ok(Ok(())) => return,
            Ok(Err(error)) => tracing::error!(%error, "error deleting partial stream file(s)"),
            Err(error) => tracing::error!(%error, "deleting partial stream file(s) panicked"),
        }
        wait = DELETE_RETRY;
    }
}

fn delete_progressive(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

fn delete_hls(playlist: &Path) -> io::Result<()> {
    let (Some(directory), Some(name)) = (playlist.parent(), playlist.file_stem()) else {
        return Ok(());
    };
    let name = name.to_string_lossy().to_lowercase();
    let mut failure = None;
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        if path.is_file() && path.to_string_lossy().to_lowercase().contains(&name) {
            tracing::debug!(path = %path.display(), "deleting HLS file");
            if let Err(error) = delete_progressive(&path) {
                failure = Some(error);
            }
        }
    }
    failure.map_or(Ok(()), Err)
}

/// `DeleteEncodedMediaCache`: empties the transcode folder at startup
/// (files only, at any depth, as Jellyfin deletes them). A symbolic link
/// is removed itself, never followed: a link to a folder elsewhere must
/// not get that folder emptied.
pub fn empty_transcode_folder(folder: &Path) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let is_folder = entry.file_type().is_ok_and(|kind| kind.is_dir());
        let removed = if is_folder {
            empty_transcode_folder(&path);
            Ok(())
        } else {
            fs::remove_file(&path)
        };
        if let Err(error) = removed {
            tracing::error!(%error, path = %path.display(), "error deleting encoded media cache file");
        }
    }
}

/// The ffmpeg log file for a job: `<log folder>/<prefix><local time>_<media
/// source id>_<8 hex>.log`, `prefix` being `FFmpeg.Transcode-`,
/// `FFmpeg.Remux-` or `FFmpeg.DirectStream-`.
#[must_use]
pub fn ffmpeg_log_file(log_folder: &Path, prefix: &str, media_source_id: &str) -> PathBuf {
    let time = Local::now().format("%Y-%m-%d_%H-%M-%S");
    let random = Uuid::new_v4().simple().to_string();
    log_folder.join(format!(
        "{prefix}{time}_{media_source_id}_{}.log",
        &random[..8]
    ))
}

fn same_text(value: Option<&str>, wanted: &str) -> bool {
    value.is_some_and(|value| value.eq_ignore_ascii_case(wanted))
}

fn same_path(left: &Path, right: &Path) -> bool {
    left.to_string_lossy().to_lowercase() == right.to_string_lossy().to_lowercase()
}

/// Waits up to `limit` for `job` to exit or its output `target` to hold
/// `SETTLED_BYTES`, whichever comes first.
async fn settle(job: &TranscodingJob, target: &Path, limit: Duration) {
    let grown = async {
        loop {
            let length = tokio::fs::metadata(target)
                .await
                .map_or(0, |metadata| metadata.len());
            if length >= SETTLED_BYTES {
                return;
            }
            tokio::time::sleep(OUTPUT_POLL).await;
        }
    };
    let _ = tokio::time::timeout(limit, async {
        tokio::select! {
            () = grown => {}
            () = job.wait_exit() => {}
        }
    })
    .await;
}
