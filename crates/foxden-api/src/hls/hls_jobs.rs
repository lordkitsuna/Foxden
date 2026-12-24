//! `HlsJobs`: the sources of natively made HLS playbacks (remuxes and GPU
//! transcodes) kept open between segment requests (Jellyfin's transcoding
//! jobs): the probed source and its segment plan, per playback. A playback's entry goes when
//! it idles, when the same device and play session start another, or when
//! too many are open.

use std::sync::Arc;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::time::Duration;
use std::time::Instant;

use foxden_core::ItemId;
use foxden_media::RemuxSource;
use foxden_media::SegmentPlan;
use uuid::Uuid;

use crate::playback::stream_limit::StreamKey;
#[cfg(feature = "gpu")]
use foxden_media::gpu_segment_lanes::GpuSegmentLanes;

/// How long an unused playback stays open.
const IDLE_LIMIT: Duration = Duration::from_secs(300);
/// Open playbacks at most; the least recently used goes first.
const MAX_OPEN: usize = 64;

/// What identifies a playback: the source, who plays it and how it is
/// cut and packaged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HlsJobKey {
    pub item_id: ItemId,
    pub media_source_id: String,
    pub device_id: Option<String>,
    pub play_session_id: Option<String>,
    /// The user it plays for (`None` for API keys).
    pub user_id: Option<Uuid>,
    /// The segment file extension, lower case (".ts", ".mp4").
    pub segment_extension: String,
    pub video_stream: Option<i32>,
    pub audio_stream: Option<i32>,
    /// The subtitle stream burnt in, if any.
    pub burnt_subtitle: Option<i32>,
    pub segment_length_ms: i32,
    /// What the video becomes: a playback changing quality is another
    /// playback.
    pub video_output: VideoOutput,
}

/// What a playback makes of its video.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VideoOutput {
    Copy,
    Transcode {
        codec: String,
        width: i32,
        height: i32,
        bitrate: i32,
    },
}

impl HlsJobKey {
    /// `KillTranscodingJobs`' match: the play session when one is named
    /// (and not one started for another device), else the device (both
    /// ignoring case; absent matches absent).
    fn stopped_by(&self, device_id: Option<&str>, play_session_id: Option<&str>) -> bool {
        let same = |ours: Option<&str>, theirs: Option<&str>| match (ours, theirs) {
            (Some(ours), Some(theirs)) => ours.eq_ignore_ascii_case(theirs),
            (None, None) => true,
            _ => false,
        };
        match play_session_id.filter(|id| !id.trim().is_empty()) {
            Some(session) => {
                same(self.play_session_id.as_deref(), Some(session))
                    && self.device_id.as_deref().is_none_or(|ours| {
                        ours.trim().is_empty()
                            || device_id.is_some_and(|theirs| ours.eq_ignore_ascii_case(theirs))
                    })
            }
            None => same(self.device_id.as_deref(), device_id),
        }
    }
}

/// What makes a playback's segments.
#[derive(Debug)]
pub enum SegmentSource {
    /// Every stream copied.
    Remux(Box<RemuxSource>),
    /// The video transcoded on the GPU, the audio copied; shared with
    /// the work making its segments.
    #[cfg(feature = "gpu")]
    Gpu(Arc<GpuSegmentLanes>),
}

impl SegmentSource {
    /// The fMP4 initialisation segment.
    #[must_use]
    pub fn init_segment(&self) -> Vec<u8> {
        match self {
            Self::Remux(remux) => remux.init_segment(),
            #[cfg(feature = "gpu")]
            Self::Gpu(lanes) => lanes.init_segment().to_vec(),
        }
    }
}

/// An open source and the plan its segments are cut by.
#[derive(Debug)]
pub struct OpenPlayback {
    pub source: SegmentSource,
    pub plan: SegmentPlan,
}

/// A playback's place: empty until its first segment opens the source.
pub type PlaybackSlot = Arc<Mutex<Option<OpenPlayback>>>;

#[derive(Debug)]
struct Entry {
    key: HlsJobKey,
    slot: PlaybackSlot,
    last_used: Instant,
}

/// The open playbacks.
#[derive(Debug, Default)]
pub struct HlsJobs {
    entries: Mutex<Vec<Entry>>,
}

impl HlsJobs {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The list; no code panics while holding it, so it is never
    /// poisoned.
    fn lock(&self) -> MutexGuard<'_, Vec<Entry>> {
        self.entries
            .lock()
            .expect("no code panics while holding the job list")
    }

    /// The slot of the playback `key`, made empty when new (Jellyfin's
    /// `KillTranscodingJobs` for the device and play session first);
    /// playbacks idle since before `now` less the limit are dropped.
    #[must_use]
    pub fn slot(&self, key: &HlsJobKey, now: Instant) -> PlaybackSlot {
        let mut entries = self.lock();
        entries.retain(|entry| now.saturating_duration_since(entry.last_used) < IDLE_LIMIT);
        if let Some(entry) = entries.iter_mut().find(|entry| entry.key == *key) {
            entry.last_used = now;
            return Arc::clone(&entry.slot);
        }
        let (device, session) = (key.device_id.as_deref(), key.play_session_id.as_deref());
        entries.retain(|entry| !entry.key.stopped_by(device, session));
        if entries.len() >= MAX_OPEN
            && let Some(oldest) = entries
                .iter()
                .enumerate()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(position, _)| position)
        {
            entries.swap_remove(oldest);
        }
        let slot = PlaybackSlot::default();
        entries.push(Entry {
            key: key.clone(),
            slot: Arc::clone(&slot),
            last_used: now,
        });
        slot
    }

    /// `KillTranscodingJobs`: closes the playbacks of a play session, or
    /// of a device when no session is named.
    pub fn stop(&self, device_id: Option<&str>, play_session_id: Option<&str>) {
        self.lock()
            .retain(|entry| !entry.key.stopped_by(device_id, play_session_id));
    }

    /// Whether a playback of the play session is open (it counts as a
    /// transcoding job, `GetTranscodingJob`).
    #[must_use]
    pub fn has_play_session(&self, play_session_id: &str) -> bool {
        self.lock().iter().any(|entry| {
            entry
                .key
                .play_session_id
                .as_deref()
                .is_some_and(|id| id.eq_ignore_ascii_case(play_session_id))
        })
    }

    /// The open playbacks of `user_id`, by `StreamKey`
    /// (idle ones dropped first).
    #[must_use]
    pub fn streams_of(&self, user_id: Uuid) -> Vec<StreamKey> {
        let mut entries = self.lock();
        let now = Instant::now();
        entries.retain(|entry| now.saturating_duration_since(entry.last_used) < IDLE_LIMIT);
        let mut streams = Vec::new();
        for entry in entries.iter() {
            if entry.key.user_id == Some(user_id) {
                streams.push(StreamKey::new(
                    entry.key.play_session_id.as_deref(),
                    entry.key.device_id.as_deref(),
                    entry.key.item_id,
                ));
            }
        }
        streams
    }

    /// Forgets the playback `key` whose source in `slot` failed; not a
    /// newer one opened for the same key meanwhile (a client retrying
    /// while a GPU segment was still failing).
    pub fn remove(&self, key: &HlsJobKey, slot: &PlaybackSlot) {
        let mut entries = self.lock();
        entries.retain(|entry| entry.key != *key || !Arc::ptr_eq(&entry.slot, slot));
    }

    /// How many playbacks are open.
    #[must_use]
    pub fn len(&self) -> usize {
        self.lock().len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;
    use std::time::Instant;

    use foxden_core::ItemId;
    use uuid::Uuid;

    use super::HlsJobKey;
    use super::HlsJobs;
    use super::IDLE_LIMIT;
    use super::VideoOutput;

    fn key(session: &str, audio: i32) -> HlsJobKey {
        HlsJobKey {
            item_id: ItemId::from_uuid(Uuid::from_u128(1)),
            media_source_id: "m".to_owned(),
            device_id: Some("d".to_owned()),
            play_session_id: Some(session.to_owned()),
            user_id: None,
            segment_extension: ".ts".to_owned(),
            video_stream: Some(0),
            audio_stream: Some(audio),
            burnt_subtitle: None,
            segment_length_ms: 6000,
            video_output: VideoOutput::Copy,
        }
    }

    #[test]
    fn slots_are_kept_replaced_and_expired() {
        let jobs = HlsJobs::new();
        let start = Instant::now();
        let first = jobs.slot(&key("a", 1), start);
        let again = jobs.slot(&key("a", 1), start + Duration::from_secs(10));
        assert!(Arc::ptr_eq(&first, &again), "the same playback");
        let _other = jobs.slot(&key("b", 1), start);
        assert_eq!(jobs.len(), 2, "another session stays");
        let switched = jobs.slot(&key("a", 2), start + Duration::from_secs(20));
        assert!(!Arc::ptr_eq(&first, &switched), "a new audio track");
        assert_eq!(jobs.len(), 2, "the session's old playback went");
        let late = jobs.slot(&key("c", 1), start + IDLE_LIMIT + Duration::from_secs(15));
        assert_eq!(jobs.len(), 2, "b idled out; a (used at 20 s) stays");
        jobs.remove(&key("c", 1), &late);
        assert_eq!(jobs.len(), 1, "removed");
        jobs.stop(Some("other"), Some("A"));
        assert_eq!(jobs.len(), 1, "not from another device");
        jobs.stop(Some("D"), Some("A"));
        assert!(jobs.is_empty(), "the session, ignoring case");
        let _again = jobs.slot(&key("a", 1), start + IDLE_LIMIT);
        jobs.stop(Some("D"), None);
        assert!(jobs.is_empty(), "the device without a session");
    }

    #[test]
    fn a_failed_playback_does_not_take_a_newer_one_along() {
        let jobs = HlsJobs::new();
        let start = Instant::now();
        let failed = jobs.slot(&key("a", 1), start);
        // The failure removed it, a retry opened another, and then a
        // request still on the failed one fails too.
        jobs.remove(&key("a", 1), &failed);
        let retried = jobs.slot(&key("a", 1), start + Duration::from_secs(1));
        assert!(!Arc::ptr_eq(&failed, &retried), "a new playback");
        jobs.remove(&key("a", 1), &failed);
        assert_eq!(jobs.len(), 1, "the newer playback stays");
        let again = jobs.slot(&key("a", 1), start + Duration::from_secs(2));
        assert!(Arc::ptr_eq(&retried, &again), "and is used");
    }
}
