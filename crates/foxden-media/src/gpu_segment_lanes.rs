//! `GpuSegmentLanes`: a GPU playback's segments, made by up to two
//! `GpuTranscode`s ("lanes"), the next segment made ahead while the
//! client fetches the one it asked for.
//!
//! One lane leaves the GPU's decode, render and encode engines idle in
//! turn; two segments at once make about twice as many frames a second
//! (`docs/pitfalls.md`, "GPU segment costs"). Each segment is decoded
//! from its own keyframe and encoded from a fresh one, so lanes can take
//! any segments. Picture subtitles cannot: their timeline needs every
//! segment's packets in order, so playbacks burning them in keep one
//! lane. A second lane opens from what the first read
//! (`TranscodeParts`): the probe and the subtitle's fonts are shared.
//!
//! A playback reads ahead only while it has the GPU to itself
//! ([`GpuPlaybacks`]): with others playing, its spare lane closes once
//! idle. A lane that cannot open, or fails a segment, while another is
//! left goes, and the segment is made again on those left; the playback
//! tries more lanes again after `RESTORE_AFTER` alone.

use std::collections::BTreeMap;
use std::collections::HashMap;
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::PoisonError;
use std::time::Duration;
use std::time::Instant;

use tokio::sync::Notify;

use crate::audio_arguments::AudioEncodingSettings;
use crate::encoding_job::EncodingJob;
use crate::gpu_playbacks::GpuPlaybacks;
use crate::gpu_playbacks::PlaybackId;
use crate::gpu_transcode::GpuTranscode;
use crate::gpu_transcode::TranscodeParts;
use crate::remux_error::RemuxError;
use crate::segment_plan::SegmentPlan;
use crate::shared_gpu::SharedGpu;
use crate::video_encoding_settings::ToneMapping;

/// Lanes at most per playback.
const MAX_LANES: usize = 2;

/// How long after a lane failed a playback keeps fewer lanes: the next
/// request after this, while it is alone, may open them again.
const RESTORE_AFTER: Duration = Duration::from_secs(60);

/// What a playback's lanes are opened from.
#[derive(Debug, Clone)]
pub struct LaneSettings {
    pub job: EncodingJob,
    pub tone_mapping: ToneMapping,
    pub audio: AudioEncodingSettings,
    /// fMP4 segments, else MPEG-TS.
    pub fmp4: bool,
}

/// The GPU and the playbacks sharing it.
#[derive(Debug, Clone)]
pub struct SharedDevice {
    pub gpu: Arc<SharedGpu>,
    pub playbacks: Arc<GpuPlaybacks>,
}

/// A GPU playback's lanes and the segments they made.
pub struct GpuSegmentLanes {
    device: SharedDevice,
    id: PlaybackId,
    /// fMP4 segments, else MPEG-TS.
    fmp4: bool,
    /// What more lanes open from.
    parts: TranscodeParts,
    plan: SegmentPlan,
    init_segment: Vec<u8>,
    state: Mutex<LaneState<GpuTranscode>>,
    /// Told whenever a segment is made (or fails).
    changed: Notify,
}

impl std::fmt::Debug for GpuSegmentLanes {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("GpuSegmentLanes")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl Drop for GpuSegmentLanes {
    fn drop(&mut self) {
        self.device.playbacks.leave(self.id);
    }
}

/// Why a segment is made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Purpose {
    /// A request waits for it.
    Asked,
    /// Ahead of the one asked for, by a playback alone on the GPU.
    Ahead,
}

/// A segment to make on a lane: an idle one, or one to open (`None`).
struct Start<L> {
    index: usize,
    lane: Option<L>,
    purpose: Purpose,
}

/// The lanes not working, and the segments being made, made and
/// waited for. Generic over the lane, so that its rules are tested
/// without a GPU.
struct LaneState<L> {
    idle: Vec<L>,
    /// Lanes open or opening.
    open: usize,
    /// The most lanes this playback may have now: `most`, or fewer since
    /// a lane failed (at `lowered`).
    limit: usize,
    /// The most lanes it may ever have: one when it burns in picture
    /// subtitles.
    most: usize,
    lowered: Option<Instant>,
    making: HashSet<usize>,
    /// Segments made (or failed), kept until asked for; requests asking
    /// for one at once share it.
    made: BTreeMap<usize, Result<Arc<Vec<u8>>, RemuxError>>,
    /// How many requests wait for each segment (none listed at 0).
    waiting: HashMap<usize, usize>,
}

impl<L> LaneState<L> {
    /// One lane open (`first`), at most `most`.
    fn new(first: L, most: usize) -> Self {
        Self {
            idle: vec![first],
            open: 1,
            limit: most,
            most,
            lowered: None,
            making: HashSet::new(),
            made: BTreeMap::new(),
            waiting: HashMap::new(),
        }
    }

    /// Whether a lane can take a segment now (an idle one, or one that
    /// may still be opened within `limit`).
    fn has_lane(&self, limit: usize) -> bool {
        !self.idle.is_empty() || self.open < limit
    }

    /// Whether segment `index` is made or being made.
    fn has(&self, index: usize) -> bool {
        self.made.contains_key(&index) || self.making.contains(&index)
    }

    /// A request starts waiting for segment `index`.
    fn wait(&mut self, index: usize) {
        *self.waiting.entry(index).or_default() += 1;
    }

    /// A request stops waiting for segment `index` (answered or
    /// cancelled). A failure is kept only for the requests waiting.
    fn stop_waiting(&mut self, index: usize) {
        let Some(count) = self.waiting.get_mut(&index) else {
            return;
        };
        *count = count.saturating_sub(1);
        if *count == 0 {
            self.waiting.remove(&index);
            if matches!(self.made.get(&index), Some(Err(_))) {
                self.made.remove(&index);
            }
        }
    }

    /// Segment `index` for one of the requests waiting for it, if made:
    /// kept while others still wait.
    fn take(&mut self, index: usize) -> Option<Result<Vec<u8>, RemuxError>> {
        let others = self.waiting.get(&index).is_some_and(|count| *count > 1);
        let made = if others {
            self.made.get(&index).cloned()?
        } else {
            self.made.remove(&index)?
        };
        Some(made.map(|bytes| Arc::try_unwrap(bytes).unwrap_or_else(|shared| (*shared).clone())))
    }

    /// For a request for segment `index` of `segments`: the segments to
    /// start, `index` when no lane is on it and one is free, and the next
    /// one too when the playback is `alone`.
    fn schedule(
        &mut self,
        index: usize,
        segments: usize,
        alone: bool,
        now: Instant,
    ) -> Vec<Start<L>> {
        // Segments the client skipped (a seek) are not kept, unless
        // another request waits for them.
        let waiting = &self.waiting;
        self.made.retain(|&made, _| {
            (made > index && made <= index + MAX_LANES) || waiting.contains_key(&made)
        });
        if alone {
            self.restore(now);
        }
        let limit = if alone { self.limit } else { 1 };
        let mut starts = Vec::new();
        if !self.has(index) && self.has_lane(limit) {
            starts.push(self.start(index, Purpose::Asked));
        }
        let next = index + 1;
        if limit > 1 && next < segments && !self.has(next) && self.has_lane(limit) {
            // Only a playback alone reads ahead.
            starts.push(self.start(next, Purpose::Ahead));
        }
        starts
    }

    /// Segment `index` given to an idle lane, or to one to open.
    fn start(&mut self, index: usize, purpose: Purpose) -> Start<L> {
        let lane = self.idle.pop();
        if lane.is_none() {
            self.open += 1;
        }
        self.making.insert(index);
        Start {
            index,
            lane,
            purpose,
        }
    }

    /// The idle lanes past the first, taken out to be closed.
    fn spare_lanes(&mut self) -> Vec<L> {
        let mut spare = Vec::new();
        while self.open > 1
            && let Some(lane) = self.idle.pop()
        {
            self.open -= 1;
            spare.push(lane);
        }
        spare
    }

    /// Records the end of segment `index`'s work at `now`; the lanes to
    /// close (others share the GPU, or the lane failed).
    fn finish(&mut self, index: usize, work: LaneWork<L>, alone: bool, now: Instant) -> Vec<L> {
        self.making.remove(&index);
        match work {
            LaneWork::Made {
                lane,
                made: Ok(bytes),
            } => {
                self.made.insert(index, Ok(Arc::new(bytes)));
                if alone || self.open == 1 {
                    self.idle.push(lane);
                    Vec::new()
                } else {
                    self.open -= 1;
                    vec![lane]
                }
            }
            LaneWork::Made {
                lane,
                made: Err(error),
            } => self.fail(index, error, Some(lane), now),
            LaneWork::NotOpened(error) | LaneWork::Lost(error) => {
                self.fail(index, error, None, now)
            }
        }
    }

    /// Segment `index` failed on `lane` (`None`: it did not open, or was
    /// lost). With another lane left this one goes, the playback keeps
    /// the lanes left for a while, and the requests waiting have the
    /// segment made again there (GPU memory, an encode session cap or a
    /// device loss surface inside making a segment); on the last lane,
    /// they get the error.
    fn fail(&mut self, index: usize, error: RemuxError, lane: Option<L>, now: Instant) -> Vec<L> {
        if self.open > 1 {
            self.open -= 1;
            self.limit = self.open;
            self.lowered = Some(now);
            tracing::warn!(
                lanes = self.open,
                segment = index,
                %error,
                "a GPU playback's lane failed; it keeps the lanes it has for now"
            );
            return lane.into_iter().collect();
        }
        match lane {
            Some(lane) => self.idle.push(lane),
            None => self.open = self.open.saturating_sub(1),
        }
        if self.waiting.contains_key(&index) {
            self.made.insert(index, Err(error));
        } else {
            tracing::warn!(segment = index, %error, "a GPU segment made ahead failed");
        }
        Vec::new()
    }

    /// The lane limit back to `most` once `RESTORE_AFTER` has passed
    /// since it was lowered.
    fn restore(&mut self, now: Instant) {
        if let Some(lowered) = self.lowered
            && now.saturating_duration_since(lowered) >= RESTORE_AFTER
        {
            self.lowered = None;
            self.limit = self.most;
            tracing::info!(
                lanes = self.most,
                "a GPU playback may open more lanes again"
            );
        }
    }
}

/// What a lane's work ended with.
enum LaneWork<L> {
    /// The segment (or why it failed), and the lane to use again.
    Made {
        lane: L,
        made: Result<Vec<u8>, RemuxError>,
    },
    /// A new lane could not be opened.
    NotOpened(RemuxError),
    /// The work panicked; the lane is gone.
    Lost(RemuxError),
}

/// A request waiting for a segment, counted until it is dropped
/// (answered or cancelled), so that its segment is not trimmed.
struct Waiter<'lanes> {
    lanes: &'lanes GpuSegmentLanes,
    index: usize,
}

impl<'lanes> Waiter<'lanes> {
    fn new(lanes: &'lanes GpuSegmentLanes, index: usize) -> Self {
        lanes.lock().wait(index);
        Self { lanes, index }
    }
}

impl Drop for Waiter<'_> {
    fn drop(&mut self) {
        self.lanes.lock().stop_waiting(self.index);
    }
}

impl GpuSegmentLanes {
    /// Opens the first lane, cutting segments by `plan`. Blocking.
    ///
    /// # Errors
    /// The device or the source cannot be opened.
    pub fn open(
        device: SharedDevice,
        settings: LaneSettings,
        plan: SegmentPlan,
    ) -> Result<Self, RemuxError> {
        let gpu = device.gpu.device()?;
        let parts =
            TranscodeParts::for_job(&settings.job, &gpu, &settings.tone_mapping, &settings.audio)?;
        let first = GpuTranscode::from_parts(&parts)?;
        let init_segment = first.init_segment();
        let most = if settings.job.burnt_picture_subtitle().is_some() {
            1
        } else {
            MAX_LANES
        };
        let id = device.playbacks.join(Instant::now());
        Ok(Self {
            device,
            id,
            fmp4: settings.fmp4,
            parts,
            plan,
            init_segment,
            state: Mutex::new(LaneState::new(first, most)),
            changed: Notify::new(),
        })
    }

    /// The fMP4 initialisation segment.
    #[must_use]
    pub fn init_segment(&self) -> &[u8] {
        &self.init_segment
    }

    /// Whether segment `index` is made and waiting to be asked for.
    #[must_use]
    pub fn is_made(&self, index: usize) -> bool {
        self.lock().made.contains_key(&index)
    }

    /// How many lanes are open (or opening).
    #[must_use]
    pub fn open_lanes(&self) -> usize {
        self.lock().open
    }

    /// Segment `index`, made by the first free lane, and the next one
    /// started on another when the playback has the GPU to itself.
    ///
    /// # Errors
    /// No such segment (`RemuxError::NoSegment`), or making it failed on
    /// the playback's last lane.
    pub async fn segment(self: &Arc<Self>, index: usize) -> Result<Vec<u8>, RemuxError> {
        let segments = self.plan.lengths().len();
        if index >= segments {
            return Err(RemuxError::NoSegment(index));
        }
        let alone = self.device.playbacks.use_alone(self.id, Instant::now());
        let _waiter = Waiter::new(self, index);
        loop {
            // Registered before looking, so a segment made in between
            // still wakes this request.
            let changed = self.changed.notified();
            let (starts, made, spare) = {
                let mut state = self.lock();
                let starts = state.schedule(index, segments, alone, Instant::now());
                let made = state.take(index);
                // With others playing, lanes past one close once idle
                // (after scheduling, which may take one of them).
                let spare = if alone {
                    Vec::new()
                } else {
                    state.spare_lanes()
                };
                (starts, made, spare)
            };
            for start in starts {
                self.start(start);
            }
            close(spare);
            if let Some(made) = made {
                return made;
            }
            changed.await;
        }
    }

    /// Makes `start`'s segment on its lane, or on one opened for it.
    fn start(self: &Arc<Self>, start: Start<GpuTranscode>) {
        let Start {
            index,
            lane,
            purpose,
        } = start;
        let lanes = Arc::clone(self);
        let work = tokio::task::spawn_blocking(move || {
            let mut lane = match lane {
                Some(lane) => lane,
                None => match GpuTranscode::from_parts(&lanes.parts) {
                    Ok(lane) => lane,
                    Err(error) => return LaneWork::NotOpened(error),
                },
            };
            // Only a segment made ahead takes the better quality level:
            // one a request waits for is made at the default, which is
            // faster (ADR 0079). Segments made ahead are made alone.
            lane.set_alone(purpose == Purpose::Ahead);
            let made = lanes.make(&mut lane, index);
            LaneWork::Made { lane, made }
        });
        let lanes = Arc::clone(self);
        tokio::spawn(async move {
            let work = work.await.unwrap_or_else(|error| {
                LaneWork::Lost(RemuxError::Gpu(format!("a segment's work failed: {error}")))
            });
            let alone = lanes.device.playbacks.is_alone(lanes.id, Instant::now());
            let spare = lanes.lock().finish(index, work, alone, Instant::now());
            close(spare);
            lanes.changed.notify_waiters();
        });
    }

    /// Segment `index` made on `lane`. Blocking.
    fn make(&self, lane: &mut GpuTranscode, index: usize) -> Result<Vec<u8>, RemuxError> {
        let device = self.device.gpu.device()?;
        if self.fmp4 {
            lane.media_segment(&device, &self.plan, index)
        } else {
            lane.ts_segment(&device, &self.plan, index)
        }
    }

    /// The state; a panic while holding it only leaves counts behind.
    fn lock(&self) -> MutexGuard<'_, LaneState<GpuTranscode>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Closes `lanes` on a blocking thread (dropping a transcode closes its
/// source's files).
fn close(lanes: Vec<GpuTranscode>) {
    if !lanes.is_empty() {
        tokio::task::spawn_blocking(move || drop(lanes));
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;
    use std::time::Instant;

    use super::LaneState;
    use super::LaneWork;
    use super::Purpose;
    use super::RESTORE_AFTER;
    use super::Start;
    use crate::remux_error::RemuxError;

    /// Lanes are numbers here; a new one is `opened`.
    fn lanes_of(starts: &[Start<u32>]) -> Vec<(usize, Option<u32>, Purpose)> {
        starts
            .iter()
            .map(|start| (start.index, start.lane, start.purpose))
            .collect()
    }

    fn made(lane: u32) -> LaneWork<u32> {
        LaneWork::Made {
            lane,
            made: Ok(vec![u8::try_from(lane).expect("small")]),
        }
    }

    fn failed(lane: u32) -> LaneWork<u32> {
        LaneWork::Made {
            lane,
            made: Err(RemuxError::Gpu("out of memory".to_owned())),
        }
    }

    #[test]
    fn a_request_alone_starts_its_segment_and_the_next() {
        let now = Instant::now();
        let mut state = LaneState::new(1, 2);
        state.wait(0);
        let starts = state.schedule(0, 4, true, now);
        assert_eq!(
            lanes_of(&starts),
            vec![(0, Some(1), Purpose::Asked), (1, None, Purpose::Ahead)],
            "the idle lane takes the request, a new one reads ahead"
        );
        assert!(state.finish(1, made(2), true, now).is_empty());
        assert!(state.finish(0, made(1), true, now).is_empty());
        assert_eq!(state.take(0), Some(Ok(vec![1])), "the segment asked for");
        state.stop_waiting(0);
        // The next request finds its segment made and reads on.
        state.wait(1);
        let starts = state.schedule(1, 4, true, now);
        assert_eq!(state.take(1), Some(Ok(vec![2])), "made ahead");
        assert_eq!(
            lanes_of(&starts),
            vec![(2, Some(1), Purpose::Ahead)],
            "taking a segment made ahead starts the next ahead"
        );
    }

    #[test]
    fn requests_for_one_segment_share_one_make() {
        let now = Instant::now();
        let mut state = LaneState::new(1, 1);
        state.wait(2);
        state.wait(2);
        assert_eq!(state.schedule(2, 4, true, now).len(), 1, "started once");
        assert!(state.schedule(2, 4, true, now).is_empty(), "not again");
        assert!(state.finish(2, made(1), true, now).is_empty());
        assert_eq!(state.take(2), Some(Ok(vec![1])), "the first request");
        state.stop_waiting(2);
        assert_eq!(state.take(2), Some(Ok(vec![1])), "the second, not remade");
        state.stop_waiting(2);
        assert!(state.made.is_empty(), "dropped once both had it");
    }

    #[test]
    fn a_segment_waited_for_is_not_trimmed() {
        let now = Instant::now();
        let mut state = LaneState::new(1, 2);
        state.made.insert(5, Ok(Arc::new(vec![5])));
        state.made.insert(9, Ok(Arc::new(vec![9])));
        state.made.insert(1, Ok(Arc::new(vec![1])));
        // One request waits for 9 (made, not yet taken); another seeks
        // back to 0.
        state.wait(9);
        state.wait(0);
        drop(state.schedule(0, 12, true, now));
        let kept: Vec<usize> = state.made.keys().copied().collect();
        assert_eq!(kept, vec![1, 9], "5 was skipped; 9 is waited for");
        assert_eq!(state.take(9), Some(Ok(vec![9])), "the other request's");
    }

    #[test]
    fn a_request_not_alone_takes_an_idle_lane_before_spare_ones_close() {
        let now = Instant::now();
        let mut state = LaneState::new(1, 2);
        state.idle.push(2);
        state.open = 2;
        state.wait(3);
        let starts = state.schedule(3, 8, false, now);
        assert_eq!(
            lanes_of(&starts),
            vec![(3, Some(2), Purpose::Asked)],
            "made at once on an idle lane, nothing ahead"
        );
        assert_eq!(state.spare_lanes(), vec![1], "the other idle lane closes");
        assert_eq!(state.open, 1, "the busy lane stays");
        assert_eq!(
            state.finish(3, made(2), false, now),
            Vec::<u32>::new(),
            "the last lane is kept"
        );
    }

    #[test]
    fn a_failure_on_a_spare_lane_is_made_again_on_the_other() {
        let now = Instant::now();
        let mut state = LaneState::new(1, 2);
        state.wait(0);
        drop(state.schedule(0, 4, true, now));
        assert_eq!(state.finish(0, failed(1), true, now), vec![1], "closed");
        assert_eq!((state.open, state.limit), (1, 1), "one lane left");
        assert_eq!(state.take(0), None, "the failure is not the answer");
        assert!(
            state.schedule(0, 4, true, now).is_empty(),
            "the other lane is busy"
        );
        assert!(state.finish(1, made(2), true, now).is_empty());
        let starts = state.schedule(0, 4, true, now);
        assert_eq!(
            lanes_of(&starts),
            vec![(0, Some(2), Purpose::Asked)],
            "made again on the lane left, nothing ahead"
        );
        // Failing there too, the request gets the error.
        assert!(state.finish(0, failed(2), true, now).is_empty());
        assert!(matches!(state.take(0), Some(Err(RemuxError::Gpu(_)))));
        assert_eq!(state.idle, vec![2], "the last lane is kept");
    }

    #[test]
    fn a_lane_that_cannot_open_leaves_the_one_there_is() {
        let now = Instant::now();
        let mut state = LaneState::new(1, 2);
        state.wait(0);
        drop(state.schedule(0, 4, true, now));
        let error = RemuxError::Gpu("no encode session".to_owned());
        assert!(
            state
                .finish(1, LaneWork::NotOpened(error), true, now)
                .is_empty()
        );
        assert_eq!((state.open, state.limit), (1, 1));
        assert!(!state.made.contains_key(&1), "nobody waits for 1");
    }

    #[test]
    fn a_failure_nobody_waits_for_is_not_kept() {
        let now = Instant::now();
        let mut state = LaneState::new(1, 1);
        let start = state.start(3, Purpose::Ahead);
        assert!(state.finish(start.index, failed(1), true, now).is_empty());
        assert!(state.made.is_empty(), "asked for later, it is made again");
        // A request that stops waiting leaves no failure behind.
        state.wait(2);
        drop(state.schedule(2, 4, true, now));
        assert!(state.finish(2, failed(1), true, now).is_empty());
        state.stop_waiting(2);
        assert!(state.made.is_empty(), "the cancelled request's failure");
    }

    #[test]
    fn a_lowered_limit_is_restored_after_a_while_alone() {
        let failed_at = Instant::now();
        let mut state = LaneState::new(1, 2);
        drop(state.schedule(0, 8, true, failed_at));
        drop(state.finish(1, failed(2), true, failed_at));
        drop(state.finish(0, made(1), true, failed_at));
        assert_eq!(state.limit, 1, "lowered");
        let soon = failed_at + Duration::from_secs(10);
        state.wait(1);
        let starts = state.schedule(1, 8, true, soon);
        assert_eq!(lanes_of(&starts), vec![(1, Some(1), Purpose::Asked)]);
        drop(state.finish(1, made(1), true, soon));
        state.stop_waiting(1);
        let shared = failed_at + RESTORE_AFTER;
        drop(state.schedule(4, 8, false, shared));
        assert_eq!(state.limit, 1, "not while others play");
        drop(state.finish(4, made(1), false, shared));
        let later = failed_at + RESTORE_AFTER + Duration::from_secs(1);
        let starts = state.schedule(6, 8, true, later);
        assert_eq!(
            lanes_of(&starts),
            vec![(6, Some(1), Purpose::Asked), (7, None, Purpose::Ahead)],
            "alone a minute after the failure, it reads ahead again"
        );
        assert_eq!(state.limit, 2);
    }
}
