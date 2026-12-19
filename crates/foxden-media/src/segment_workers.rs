//! Segment-parallel HLS encoding (ADR 0024): one playback's segments cut
//! into chunks of consecutive segments, each encoded by its own ffmpeg
//! worker seeking to the chunk's start, several at a time, behind one
//! `TranscodingJob`. The throttler's pause and resume keys and `stop`'s
//! `q` reach every worker; no chunk starts while the job is paused or
//! stopping; the job's progress is the contiguous frontier (every segment
//! before it complete). Further workers start once the first segment is
//! complete, so the first one has the cores to itself. The group's speed
//! (ADR 0025) is each worker's: the segments completed while every
//! worker runs, before the throttler first pauses the job, per worker.
//! The segment at the client is written by one worker, so that is the
//! speed playback depends on. A worker that ends
//! before its chunk is done (stopped, killed, failed) leaves its last
//! segment file half written: that file is deleted. A failing worker ends
//! the job with its exit code.

use std::collections::BTreeMap;
use std::fmt;
use std::io;
use std::path::Path;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;
use std::time::Instant;

use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::sync::mpsc;
use tokio::sync::watch;
use uuid::Uuid;

use crate::encoder_speeds::SpeedLearning;
use crate::ffmpeg_command::FfmpegCommand;
use crate::transcoding_job::JobIdentity;
use crate::transcoding_job::JobState;
use crate::transcoding_job::TranscodingJob;
use crate::transcoding_job::WorkerInput;

/// How often the coordinator looks at the files and the throttle.
const POLL: Duration = Duration::from_millis(250);
/// Segments each worker completes before the group's speed counts: a
/// worker is part way through a segment at both ends of the count.
const SAMPLE_SEGMENTS_PER_WORKER: i32 = 10;
const TICKS_PER_SECOND: f64 = 10_000_000.0;

/// The segments a worker encodes: `first` and the `count` after it (to
/// the end of the stream when `None`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chunk {
    pub first: i32,
    pub count: Option<i32>,
}

/// A chunk a worker has taken: segments `first..end`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkStatus {
    pub first: i32,
    pub end: i32,
    /// Its worker finished it.
    pub done: bool,
}

/// The chunks of a running group.
#[derive(Debug, Clone, Default)]
pub struct ParallelState {
    pub chunks: Vec<ChunkStatus>,
    /// The first segment not known complete.
    pub frontier: i32,
}

/// The worker's command for a chunk.
pub type ChunkCommand = Arc<dyn Fn(Chunk) -> FfmpegCommand + Send + Sync>;
/// The file of a segment.
pub type SegmentPath = Arc<dyn Fn(i32) -> PathBuf + Send + Sync>;

/// How a playback's encode is split.
#[derive(Clone)]
pub struct ParallelPlan {
    /// Workers at a time (at least 1).
    pub workers: usize,
    /// Segments per chunk (at least 1).
    pub chunk_segments: i32,
    /// The first segment the group writes.
    pub first: i32,
    /// One past the stream's last segment.
    pub end: i32,
    /// Where segment `first` starts, and the length of every segment.
    pub first_start_ticks: i64,
    pub segment_ticks: i64,
    pub command: ChunkCommand,
    pub segment_path: SegmentPath,
}

impl fmt::Debug for ParallelPlan {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ParallelPlan")
            .field("workers", &self.workers)
            .field("chunk_segments", &self.chunk_segments)
            .field("first", &self.first)
            .field("end", &self.end)
            .field("first_start_ticks", &self.first_start_ticks)
            .field("segment_ticks", &self.segment_ticks)
            .finish_non_exhaustive()
    }
}

/// The same numbers and the same closures.
impl PartialEq for ParallelPlan {
    fn eq(&self, other: &Self) -> bool {
        self.workers == other.workers
            && self.chunk_segments == other.chunk_segments
            && self.first == other.first
            && self.end == other.end
            && self.first_start_ticks == other.first_start_ticks
            && self.segment_ticks == other.segment_ticks
            && Arc::ptr_eq(&self.command, &other.command)
            && Arc::ptr_eq(&self.segment_path, &other.segment_path)
    }
}

impl Eq for ParallelPlan {}

impl ParallelPlan {
    /// The chunk starting at segment `first`.
    fn chunk_at(&self, first: i32) -> Chunk {
        let count = self.chunk_segments.max(1);
        Chunk {
            first,
            count: (first + count < self.end).then_some(count),
        }
    }

    fn chunk_end(&self, chunk: Chunk) -> i32 {
        chunk.count.map_or(self.end, |count| chunk.first + count)
    }
}

/// A worker that has ended: its chunk's first segment and exit code.
type WorkerExit = (i32, Option<i32>);

/// Starts the group's first worker and its coordinator.
///
/// # Errors
/// The first worker cannot start.
pub(crate) async fn spawn(
    ffmpeg: &Path,
    identity: JobIdentity,
    plan: ParallelPlan,
    learning: Option<SpeedLearning>,
) -> io::Result<Arc<TranscodingJob>> {
    let (exited_sender, exited) = watch::channel(false);
    let (kill, _) = watch::channel(false);
    let parallel = ParallelState {
        chunks: Vec::new(),
        frontier: plan.first,
    };
    let job = Arc::new(TranscodingJob {
        id: Uuid::new_v4().simple().to_string(),
        identity,
        state: Mutex::new(JobState::new(Some(parallel))),
        stdin: tokio::sync::Mutex::new(Vec::new()),
        exited,
        kill,
        learning,
        playback_steps: None,
        started: Instant::now(),
    });
    let (finished, exits) = mpsc::unbounded_channel();
    start_worker(ffmpeg, &job, &plan, plan.chunk_at(plan.first), &finished).await?;
    let coordinator = Coordinator {
        ffmpeg: ffmpeg.to_path_buf(),
        job: Arc::clone(&job),
        next: plan.chunk_end(plan.chunk_at(plan.first)),
        plan,
        running: 1,
        failure: None,
        finished,
        speed: GroupSpeed::default(),
    };
    tokio::spawn(coordinator.run(exits, exited_sender));
    Ok(job)
}

/// Starts a worker on `chunk`; its exit is sent to `finished`.
async fn start_worker(
    ffmpeg: &Path,
    job: &Arc<TranscodingJob>,
    plan: &ParallelPlan,
    chunk: Chunk,
    finished: &mpsc::UnboundedSender<WorkerExit>,
) -> io::Result<()> {
    let command = (plan.command)(chunk);
    let mut log = tokio::fs::File::create(&command.log_file).await?;
    let line = format!("{} {}\n\n", ffmpeg.display(), command.arguments.join(" "));
    log.write_all(line.as_bytes()).await?;
    tracing::info!(
        chunk = chunk.first,
        "{} {}",
        ffmpeg.display(),
        command.arguments.join(" ")
    );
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
    let mut child = command.confinement.spawn(&mut process)?;
    if let Some(stdin) = child.stdin.take() {
        job.stdin.lock().await.push(WorkerInput {
            chunk_first: chunk.first,
            stdin,
        });
    }
    if let Some(parallel) = job.lock().parallel.as_mut() {
        parallel.chunks.push(ChunkStatus {
            first: chunk.first,
            end: plan.chunk_end(chunk),
            done: false,
        });
    }
    if let Some(mut stderr) = child.stderr.take() {
        tokio::spawn(async move {
            let _ = tokio::io::copy(&mut stderr, &mut log).await;
        });
    }
    let mut kill = job.kill.subscribe();
    let finished = finished.clone();
    tokio::spawn(async move {
        let status = tokio::select! {
            status = child.wait() => status,
            () = async {
                let _ = kill.wait_for(|kill| *kill).await;
            } => {
                let _ = child.start_kill();
                child.wait().await
            }
        };
        let code = status.ok().and_then(|status| status.code());
        let _ = finished.send((chunk.first, code));
    });
    Ok(())
}

/// Hands out chunks and follows the workers.
struct Coordinator {
    ffmpeg: PathBuf,
    job: Arc<TranscodingJob>,
    plan: ParallelPlan,
    /// The first segment no worker has taken.
    next: i32,
    running: usize,
    /// A worker failed (its exit code), or one could not start (`None`).
    failure: Option<Option<i32>>,
    finished: mpsc::UnboundedSender<WorkerExit>,
    speed: GroupSpeed,
}

/// The measuring of a group's speed.
#[derive(Debug, Default)]
struct GroupSpeed {
    /// Per chunk (by its first segment), the segments known complete.
    complete: BTreeMap<i32, i32>,
    /// When every worker was first running, and the segments complete then.
    since: Option<(Instant, i32)>,
    /// Fewer workers run now, or the throttler paused: the sample stands.
    over: bool,
}

/// Times real time each of `workers` encoded: `segments` of
/// `segment_ticks` in `elapsed`.
fn worker_speed(segments: i32, segment_ticks: i64, elapsed: Duration, workers: usize) -> f32 {
    #[expect(
        clippy::cast_precision_loss,
        reason = "segment lengths and worker counts are far below 2^52"
    )]
    let speed = f64::from(segments) * (segment_ticks as f64 / TICKS_PER_SECOND)
        / elapsed.as_secs_f64()
        / workers.max(1) as f64;
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a speed, kept as f32 like ffmpeg's"
    )]
    let speed = speed as f32;
    speed
}

impl Coordinator {
    async fn run(
        mut self,
        mut exits: mpsc::UnboundedReceiver<WorkerExit>,
        exited: watch::Sender<bool>,
    ) {
        loop {
            self.update_frontier();
            let ending = self.ending();
            if !ending {
                self.start_workers().await;
            }
            self.measure_speed();
            let all_taken = self.next >= self.plan.end;
            if self.running == 0 && (all_taken || ending || self.failure.is_some()) {
                break;
            }
            tokio::select! {
                Some((first, code)) = exits.recv() => self.worker_ended(first, code).await,
                () = tokio::time::sleep(POLL) => {}
            }
        }
        self.update_frontier();
        let complete = self.next >= self.plan.end && self.all_done();
        let code = match self.failure {
            Some(code) => code,
            None if complete => Some(0),
            None => None,
        };
        match code {
            Some(0) => tracing::info!("FFmpeg workers finished"),
            other => tracing::info!(code = ?other, "FFmpeg workers ended"),
        }
        let sample = self.job.lock().speed_sample;
        if let (Some(learning), Some(speed)) = (self.job.learning.clone(), sample) {
            tracing::info!(?learning.key, speed, "learned the speed of FFmpeg workers");
            let _ = tokio::task::spawn_blocking(move || learning.store.record(learning.key, speed))
                .await;
        }
        {
            let mut state = self.job.lock();
            state.exit_code = code;
            state.timer.created = false;
            state.timer.generation += 1;
        }
        let _ = exited.send(true);
    }

    /// Stopping, killed, or failed: no new chunks.
    fn ending(&self) -> bool {
        let stopped = self.job.lock().throttle.stopped;
        stopped || *self.job.kill.borrow() || self.failure.is_some()
    }

    fn all_done(&self) -> bool {
        let state = self.job.lock();
        state
            .parallel
            .as_ref()
            .is_some_and(|parallel| parallel.chunks.iter().all(|chunk| chunk.done))
    }

    /// Starts workers on the next chunks while there is room: one until
    /// the first segment is complete, then `workers`; none while paused.
    async fn start_workers(&mut self) {
        let (paused, frontier) = {
            let state = self.job.lock();
            let frontier = state
                .parallel
                .as_ref()
                .map_or(self.plan.first, |parallel| parallel.frontier);
            (state.throttle.paused, frontier)
        };
        let room = if frontier > self.plan.first {
            self.plan.workers.max(1)
        } else {
            1
        };
        while !paused && self.running < room && self.next < self.plan.end {
            let chunk = self.plan.chunk_at(self.next);
            match start_worker(&self.ffmpeg, &self.job, &self.plan, chunk, &self.finished).await {
                Ok(()) => {
                    self.running += 1;
                    self.next = self.plan.chunk_end(chunk);
                }
                Err(error) => {
                    tracing::error!(%error, chunk = chunk.first, "cannot start an FFmpeg worker");
                    self.failure = Some(None);
                    let _ = self.job.kill.send(true);
                    return;
                }
            }
        }
    }

    /// Follows the group's speed while every worker runs and the throttler
    /// has not paused it, keeping the longest count as the job's sample.
    fn measure_speed(&mut self) {
        if self.job.learning.is_none() || self.speed.over {
            return;
        }
        let paused = self.job.lock().throttle.ever_paused;
        let all_running = self.running >= self.plan.workers;
        if paused || (!all_running && self.speed.since.is_some()) {
            self.speed.over = true;
            return;
        }
        if !all_running {
            return;
        }
        let complete = self.complete_segments();
        let Some((since, at_start)) = self.speed.since else {
            self.speed.since = Some((Instant::now(), complete));
            return;
        };
        let segments = complete - at_start;
        let workers = self.plan.workers.max(1);
        let needed = i32::try_from(workers)
            .unwrap_or(i32::MAX)
            .saturating_mul(SAMPLE_SEGMENTS_PER_WORKER);
        if segments >= needed {
            let speed = worker_speed(segments, self.plan.segment_ticks, since.elapsed(), workers);
            self.job.lock().speed_sample = Some(speed);
        }
    }

    /// The segments complete in every chunk taken: a running chunk's
    /// segment is complete once the next one exists.
    fn complete_segments(&mut self) -> i32 {
        let chunks = self
            .job
            .lock()
            .parallel
            .as_ref()
            .map(|parallel| parallel.chunks.clone())
            .unwrap_or_default();
        let mut total = 0;
        for chunk in chunks {
            let known = self.speed.complete.entry(chunk.first).or_insert(0);
            if chunk.done {
                *known = chunk.end - chunk.first;
            } else {
                while chunk.first + *known + 1 < chunk.end
                    && (self.plan.segment_path)(chunk.first + *known + 1).exists()
                {
                    *known += 1;
                }
            }
            total += *known;
        }
        total
    }

    /// A worker ended: its chunk is done, or interrupted (its half-written
    /// segment deleted), or failed (the others killed).
    async fn worker_ended(&mut self, first: i32, code: Option<i32>) {
        self.running = self.running.saturating_sub(1);
        self.job
            .stdin
            .lock()
            .await
            .retain(|input| input.chunk_first != first);
        let interrupted = self.job.lock().throttle.stopped || *self.job.kill.borrow();
        let end = {
            let mut state = self.job.lock();
            let chunk = state.parallel.as_mut().and_then(|parallel| {
                parallel
                    .chunks
                    .iter_mut()
                    .find(|chunk| chunk.first == first)
            });
            let Some(chunk) = chunk else {
                return;
            };
            if code == Some(0) && !interrupted {
                chunk.done = true;
                return;
            }
            chunk.end
        };
        if code != Some(0) && !interrupted {
            tracing::error!(?code, chunk = first, "an FFmpeg worker failed");
            self.failure = Some(code);
            let _ = self.job.kill.send(true);
        }
        let mut index = end - 1;
        while index >= first {
            let path = (self.plan.segment_path)(index);
            if tokio::fs::remove_file(&path).await.is_ok() {
                tracing::debug!(path = %path.display(), "deleted an unfinished segment");
                break;
            }
            index -= 1;
        }
    }

    /// The frontier and the job's progress from the chunks and files.
    fn update_frontier(&self) {
        let mut state = self.job.lock();
        let Some(parallel) = state.parallel.as_mut() else {
            return;
        };
        let mut index = self.plan.first;
        loop {
            let chunk = parallel
                .chunks
                .iter()
                .find(|chunk| (chunk.first..chunk.end).contains(&index));
            match chunk {
                Some(chunk) if chunk.done => index = chunk.end,
                Some(chunk) => {
                    while index + 1 < chunk.end && (self.plan.segment_path)(index + 1).exists() {
                        index += 1;
                    }
                    break;
                }
                None => break,
            }
        }
        parallel.frontier = index;
        let done_segments = i64::from(index - self.plan.first);
        state.progress.position_ticks =
            Some(self.plan.first_start_ticks + done_segments * self.plan.segment_ticks);
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::Duration;

    use foxden_os::Confinement;
    use foxden_os::Priority;

    use super::Chunk;
    use super::ParallelPlan;
    use crate::ffmpeg_command::FfmpegCommand;

    #[test]
    fn a_groups_speed_is_each_workers() {
        let three_seconds = 30_000_000;
        let speed = super::worker_speed(20, three_seconds, Duration::from_secs(10), 3);
        assert!(
            (speed - 2.0).abs() < 1e-6,
            "60 s in 10 s by 3 workers: {speed}"
        );
    }

    fn plan(end: i32) -> ParallelPlan {
        ParallelPlan {
            workers: 2,
            chunk_segments: 10,
            first: 5,
            end,
            first_start_ticks: 0,
            segment_ticks: 30_000_000,
            command: Arc::new(|_| FfmpegCommand {
                arguments: Vec::new(),
                working_directory: None,
                log_file: PathBuf::new(),
                runtime_ticks: None,
                start_ticks: None,
                confinement: Confinement::for_program(Path::new("ffmpeg"), Priority::Normal),
            }),
            segment_path: Arc::new(|index| PathBuf::from(format!("{index}.ts"))),
        }
    }

    #[test]
    fn chunks() {
        let plan = plan(30);
        assert_eq!(
            plan.chunk_at(5),
            Chunk {
                first: 5,
                count: Some(10)
            }
        );
        assert_eq!(plan.chunk_end(plan.chunk_at(5)), 15);
        assert_eq!(
            plan.chunk_at(25),
            Chunk {
                first: 25,
                count: None
            },
            "the last runs to the end"
        );
        assert_eq!(plan.chunk_end(plan.chunk_at(25)), 30);
        assert_eq!(
            plan.chunk_at(20),
            Chunk {
                first: 20,
                count: None
            },
            "exactly to the end"
        );
    }
}
