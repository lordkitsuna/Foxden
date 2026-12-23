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
//! lane.
//!
//! A playback reads ahead only while it has the GPU to itself
//! ([`GpuPlaybacks`]): with others playing, its spare lane closes once
//! idle. A spare lane that cannot open (an encode session limit, GPU
//! memory) leaves the playback on the lanes it has.

use std::collections::BTreeMap;
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::PoisonError;
use std::time::Instant;

use tokio::sync::Notify;

use crate::audio_arguments::AudioEncodingSettings;
use crate::encoding_job::EncodingJob;
use crate::gpu_playbacks::GpuPlaybacks;
use crate::gpu_playbacks::PlaybackId;
use crate::gpu_transcode::GpuTranscode;
use crate::remux_error::RemuxError;
use crate::segment_plan::SegmentPlan;
use crate::shared_gpu::SharedGpu;
use crate::video_encoding_settings::ToneMapping;

/// Lanes at most per playback.
const MAX_LANES: usize = 2;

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
    settings: LaneSettings,
    plan: SegmentPlan,
    init_segment: Vec<u8>,
    state: Mutex<LaneState>,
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

/// The lanes not working, and the segments being made and made.
#[derive(Default)]
struct LaneState {
    idle: Vec<GpuTranscode>,
    /// Lanes open or opening.
    open: usize,
    /// The most lanes this playback may have: one when it burns in
    /// picture subtitles or a spare lane could not open.
    limit: usize,
    making: HashSet<usize>,
    made: BTreeMap<usize, Result<Vec<u8>, RemuxError>>,
}

impl LaneState {
    /// Whether a lane can take a segment now (an idle one, or one that
    /// may still be opened within `limit`).
    fn has_lane(&self, limit: usize) -> bool {
        !self.idle.is_empty() || self.open < limit
    }

    /// Whether segment `index` is made or being made.
    fn has(&self, index: usize) -> bool {
        self.made.contains_key(&index) || self.making.contains(&index)
    }

    /// The idle lanes past the first, taken out to be closed.
    fn spare_lanes(&mut self) -> Vec<GpuTranscode> {
        let mut spare = Vec::new();
        while self.open > 1
            && let Some(lane) = self.idle.pop()
        {
            self.open -= 1;
            spare.push(lane);
        }
        spare
    }
}

/// What a lane's work ended with.
enum LaneWork {
    /// The segment (or why it failed), and the lane to use again.
    Made {
        lane: Box<GpuTranscode>,
        made: Result<Vec<u8>, RemuxError>,
    },
    /// A new lane could not be opened.
    NotOpened(RemuxError),
    /// The work panicked; the lane is gone.
    Lost(RemuxError),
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
        let first = open_lane(&device.gpu, &settings)?;
        let init_segment = first.init_segment();
        let limit = if settings.job.burnt_picture_subtitle().is_some() {
            1
        } else {
            MAX_LANES
        };
        let id = device.playbacks.join(Instant::now());
        Ok(Self {
            device,
            id,
            settings,
            plan,
            init_segment,
            state: Mutex::new(LaneState {
                idle: vec![first],
                open: 1,
                limit,
                ..LaneState::default()
            }),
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
    /// No such segment (`RemuxError::NoSegment`), or making it failed.
    pub async fn segment(self: &Arc<Self>, index: usize) -> Result<Vec<u8>, RemuxError> {
        if index >= self.plan.lengths().len() {
            return Err(RemuxError::NoSegment(index));
        }
        let alone = self.device.playbacks.use_alone(self.id, Instant::now());
        loop {
            // Registered before looking, so a segment made in between
            // still wakes this request.
            let changed = self.changed.notified();
            let (spare, made) = {
                let mut state = self.lock();
                // With others playing, the spare lane closes once idle.
                let spare = if alone {
                    Vec::new()
                } else {
                    state.spare_lanes()
                };
                if let Some(made) = state.made.remove(&index) {
                    (spare, Some(made))
                } else {
                    self.schedule(&mut state, index, alone);
                    (spare, None)
                }
            };
            close(spare);
            if let Some(made) = made {
                return made;
            }
            changed.await;
        }
    }

    /// Starts segment `index` when no lane is on it and one is free, and
    /// the next one too when the playback is `alone`.
    fn schedule(self: &Arc<Self>, state: &mut LaneState, index: usize, alone: bool) {
        // Segments the client skipped (a seek) are not kept.
        state
            .made
            .retain(|&made, _| made > index && made <= index + MAX_LANES);
        let limit = if alone { state.limit } else { 1 };
        if !state.making.contains(&index) && state.has_lane(limit) {
            self.start(state, index, alone);
        }
        let next = index + 1;
        if limit > 1
            && next < self.plan.lengths().len()
            && !state.has(next)
            && state.has_lane(limit)
        {
            // Only a playback alone reads ahead.
            self.start(state, next, true);
        }
    }

    /// Makes segment `index` on an idle lane, or on one opened for it,
    /// at the quality of a playback `alone` on the GPU or not.
    fn start(self: &Arc<Self>, state: &mut LaneState, index: usize, alone: bool) {
        let lane = state.idle.pop();
        if lane.is_none() {
            state.open += 1;
        }
        state.making.insert(index);
        let lanes = Arc::clone(self);
        let work = tokio::task::spawn_blocking(move || {
            let mut lane = match lane {
                Some(lane) => lane,
                None => match open_lane(&lanes.device.gpu, &lanes.settings) {
                    Ok(lane) => lane,
                    Err(error) => return LaneWork::NotOpened(error),
                },
            };
            lane.set_alone(alone);
            let made = lanes.make(&mut lane, index);
            LaneWork::Made {
                lane: Box::new(lane),
                made,
            }
        });
        let lanes = Arc::clone(self);
        tokio::spawn(async move {
            let work = work.await.unwrap_or_else(|error| {
                LaneWork::Lost(RemuxError::Gpu(format!("a segment's work failed: {error}")))
            });
            let spare = lanes.finish(index, work);
            close(spare);
            lanes.changed.notify_waiters();
        });
    }

    /// Records the end of segment `index`'s work; a lane to close when
    /// others now share the GPU.
    fn finish(&self, index: usize, work: LaneWork) -> Vec<GpuTranscode> {
        let alone = self.device.playbacks.is_alone(self.id, Instant::now());
        let mut state = self.lock();
        state.making.remove(&index);
        let mut spare = Vec::new();
        match work {
            LaneWork::Made { lane, made } => {
                if alone || state.open == 1 {
                    state.idle.push(*lane);
                } else {
                    state.open -= 1;
                    spare.push(*lane);
                }
                state.made.insert(index, made);
            }
            LaneWork::NotOpened(error) => {
                state.open -= 1;
                if state.open == 0 {
                    // The only lane: the segment cannot be made.
                    state.made.insert(index, Err(error));
                } else {
                    // The segment is made again on the lanes there are.
                    state.limit = state.open;
                    tracing::warn!(
                        lanes = state.open,
                        %error,
                        "a GPU playback could not open another lane; it keeps the ones it has"
                    );
                }
            }
            LaneWork::Lost(error) => {
                state.open -= 1;
                state.made.insert(index, Err(error));
            }
        }
        spare
    }

    /// Segment `index` made on `lane`. Blocking.
    fn make(&self, lane: &mut GpuTranscode, index: usize) -> Result<Vec<u8>, RemuxError> {
        let device = self.device.gpu.device()?;
        if self.settings.fmp4 {
            lane.media_segment(&device, &self.plan, index)
        } else {
            lane.ts_segment(&device, &self.plan, index)
        }
    }

    /// The state; a panic while holding it only leaves counts behind.
    fn lock(&self) -> MutexGuard<'_, LaneState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Closes `lanes` on a blocking thread (freeing GPU objects may wait
/// for the device).
fn close(lanes: Vec<GpuTranscode>) {
    if !lanes.is_empty() {
        tokio::task::spawn_blocking(move || drop(lanes));
    }
}

/// A new lane for `settings`' job. Blocking.
fn open_lane(gpu: &SharedGpu, settings: &LaneSettings) -> Result<GpuTranscode, RemuxError> {
    let device = gpu.device()?;
    GpuTranscode::open_job(
        &settings.job,
        &device,
        &settings.tone_mapping,
        &settings.audio,
    )
}
