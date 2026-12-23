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

use std::collections::BTreeMap;
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::PoisonError;

use tokio::sync::Notify;

use crate::audio_arguments::AudioEncodingSettings;
use crate::encoding_job::EncodingJob;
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

/// A GPU playback's lanes and the segments they made.
pub struct GpuSegmentLanes {
    gpu: Arc<SharedGpu>,
    settings: LaneSettings,
    plan: SegmentPlan,
    init_segment: Vec<u8>,
    max_lanes: usize,
    state: Mutex<LaneState>,
    /// Told whenever a segment is made (or fails).
    changed: Notify,
}

impl std::fmt::Debug for GpuSegmentLanes {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("GpuSegmentLanes")
            .field("max_lanes", &self.max_lanes)
            .finish_non_exhaustive()
    }
}

/// The lanes not working, and the segments being made and made.
#[derive(Default)]
struct LaneState {
    idle: Vec<GpuTranscode>,
    /// Lanes open or opening.
    open: usize,
    making: HashSet<usize>,
    made: BTreeMap<usize, Result<Vec<u8>, RemuxError>>,
}

impl LaneState {
    /// Whether a lane can take a segment now (an idle one, or one that
    /// may still be opened).
    fn has_lane(&self, max_lanes: usize) -> bool {
        !self.idle.is_empty() || self.open < max_lanes
    }

    /// Whether segment `index` is made or being made.
    fn has(&self, index: usize) -> bool {
        self.made.contains_key(&index) || self.making.contains(&index)
    }
}

impl GpuSegmentLanes {
    /// Opens the first lane, cutting segments by `plan`. Blocking.
    ///
    /// # Errors
    /// The device or the source cannot be opened.
    pub fn open(
        gpu: Arc<SharedGpu>,
        settings: LaneSettings,
        plan: SegmentPlan,
    ) -> Result<Self, RemuxError> {
        let first = open_lane(&gpu, &settings)?;
        let init_segment = first.init_segment();
        let max_lanes = if settings.job.burnt_picture_subtitle().is_some() {
            1
        } else {
            MAX_LANES
        };
        Ok(Self {
            gpu,
            settings,
            plan,
            init_segment,
            max_lanes,
            state: Mutex::new(LaneState {
                idle: vec![first],
                open: 1,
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

    /// Segment `index`, made by the first free lane, and the next one
    /// started on another when there is one.
    ///
    /// # Errors
    /// No such segment (`RemuxError::NoSegment`), or making it failed.
    pub async fn segment(self: &Arc<Self>, index: usize) -> Result<Vec<u8>, RemuxError> {
        if index >= self.plan.lengths().len() {
            return Err(RemuxError::NoSegment(index));
        }
        loop {
            // Registered before looking, so a segment made in between
            // still wakes this request.
            let changed = self.changed.notified();
            {
                let mut state = self.lock();
                if let Some(made) = state.made.remove(&index) {
                    return made;
                }
                // Segments the client skipped (a seek) are not kept.
                state
                    .made
                    .retain(|&made, _| made > index && made <= index + MAX_LANES);
                if !state.making.contains(&index) && state.has_lane(self.max_lanes) {
                    self.start(&mut state, index);
                }
                let next = index + 1;
                if next < self.plan.lengths().len()
                    && !state.has(next)
                    && state.has_lane(self.max_lanes)
                {
                    self.start(&mut state, next);
                }
            }
            changed.await;
        }
    }

    /// Makes segment `index` on an idle lane, or on one opened for it.
    fn start(self: &Arc<Self>, state: &mut LaneState, index: usize) {
        let lane = state.idle.pop();
        if lane.is_none() {
            state.open += 1;
        }
        state.making.insert(index);
        let lanes = Arc::clone(self);
        let work = tokio::task::spawn_blocking(move || {
            let mut lane = match lane {
                Some(lane) => lane,
                None => match open_lane(&lanes.gpu, &lanes.settings) {
                    Ok(lane) => lane,
                    Err(error) => return (None, Err(error)),
                },
            };
            let made = lanes.make(&mut lane, index);
            (Some(lane), made)
        });
        let lanes = Arc::clone(self);
        tokio::spawn(async move {
            let (lane, made) = work.await.unwrap_or_else(|error| {
                (
                    None,
                    Err(RemuxError::Gpu(format!("a segment's work failed: {error}"))),
                )
            });
            {
                let mut state = lanes.lock();
                state.making.remove(&index);
                match lane {
                    Some(lane) => state.idle.push(lane),
                    None => state.open -= 1,
                }
                state.made.insert(index, made);
            }
            lanes.changed.notify_waiters();
        });
    }

    /// Segment `index` made on `lane`. Blocking.
    fn make(&self, lane: &mut GpuTranscode, index: usize) -> Result<Vec<u8>, RemuxError> {
        let device = self.gpu.device()?;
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
