//! `GpuFallbacks`: which HLS playbacks have had a GPU source open, and
//! which went on with ffmpeg because the GPU twice failed to open theirs.
//! A playback may change to ffmpeg only before the GPU made any of it:
//! ffmpeg's segments do not decode with the GPU's fMP4 init segment, and
//! an encoder change inside an MPEG-TS stream is a change of parameter
//! sets players need not follow.

use std::sync::Mutex;
use std::sync::MutexGuard;
use std::time::Duration;
use std::time::Instant;

use crate::hls::hls_jobs::HlsJobKey;

/// How long a playback is remembered after its last request: longer
/// than `HlsJobs` keeps its source, since a client paused that long still
/// holds the GPU's init segment.
const IDLE_LIMIT: Duration = Duration::from_secs(6 * 60 * 60);
/// Playbacks remembered at most; the least recently used goes first.
const MAX_REMEMBERED: usize = 256;

/// What the GPU did for a playback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuOutcome {
    /// A GPU source opened: its segments are the GPU's.
    Opened,
    /// The GPU failed to open it twice: ffmpeg makes it.
    FellBack,
}

#[derive(Debug)]
struct Record {
    key: HlsJobKey,
    outcome: GpuOutcome,
    last_used: Instant,
}

/// The playbacks remembered.
#[derive(Debug, Default)]
pub struct GpuFallbacks {
    records: Mutex<Vec<Record>>,
}

impl GpuFallbacks {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The list; no code panics while holding it, so it is never
    /// poisoned.
    fn lock(&self) -> MutexGuard<'_, Vec<Record>> {
        self.records
            .lock()
            .expect("no code panics while holding the GPU fallbacks")
    }

    /// What the GPU did for `key`, if anything (forgetting playbacks
    /// idle since before `now` less the limit).
    #[must_use]
    pub fn outcome(&self, key: &HlsJobKey, now: Instant) -> Option<GpuOutcome> {
        let mut records = self.lock();
        records.retain(|record| now.saturating_duration_since(record.last_used) < IDLE_LIMIT);
        let record = records.iter_mut().find(|record| record.key == *key)?;
        record.last_used = now;
        Some(record.outcome)
    }

    /// Records `outcome` for `key`. A playback that fell back stays with
    /// ffmpeg.
    pub fn record(&self, key: &HlsJobKey, outcome: GpuOutcome, now: Instant) {
        let mut records = self.lock();
        if let Some(record) = records.iter_mut().find(|record| record.key == *key) {
            if record.outcome != GpuOutcome::FellBack {
                record.outcome = outcome;
            }
            record.last_used = now;
            return;
        }
        if records.len() >= MAX_REMEMBERED
            && let Some(oldest) = records
                .iter()
                .enumerate()
                .min_by_key(|(_, record)| record.last_used)
                .map(|(position, _)| position)
        {
            records.swap_remove(oldest);
        }
        records.push(Record {
            key: key.clone(),
            outcome,
            last_used: now,
        });
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;
    use std::time::Instant;

    use foxden_core::ItemId;
    use uuid::Uuid;

    use super::GpuFallbacks;
    use super::GpuOutcome;
    use super::IDLE_LIMIT;
    use super::MAX_REMEMBERED;
    use crate::hls::hls_jobs::HlsJobKey;
    use crate::hls::hls_jobs::VideoOutput;

    fn key(session: usize) -> HlsJobKey {
        HlsJobKey {
            item_id: ItemId::from_uuid(Uuid::nil()),
            media_source_id: "source".to_owned(),
            device_id: Some("device".to_owned()),
            play_session_id: Some(format!("session {session}")),
            user_id: None,
            segment_extension: ".mp4".to_owned(),
            video_stream: Some(0),
            audio_stream: Some(1),
            burnt_subtitle: None,
            segment_length_ms: 6000,
            video_output: VideoOutput::Copy,
        }
    }

    #[test]
    fn a_playback_that_fell_back_stays_with_ffmpeg() {
        let fallbacks = GpuFallbacks::new();
        let now = Instant::now();
        assert_eq!(fallbacks.outcome(&key(1), now), None);
        fallbacks.record(&key(1), GpuOutcome::FellBack, now);
        fallbacks.record(&key(1), GpuOutcome::Opened, now);
        assert_eq!(fallbacks.outcome(&key(1), now), Some(GpuOutcome::FellBack));
        fallbacks.record(&key(2), GpuOutcome::Opened, now);
        assert_eq!(fallbacks.outcome(&key(2), now), Some(GpuOutcome::Opened));
    }

    #[test]
    fn idle_and_surplus_playbacks_are_forgotten() {
        let fallbacks = GpuFallbacks::new();
        let start = Instant::now();
        fallbacks.record(&key(0), GpuOutcome::FellBack, start);
        let later = start + IDLE_LIMIT + Duration::from_secs(1);
        assert_eq!(fallbacks.outcome(&key(0), later), None);
        for session in 0..=MAX_REMEMBERED {
            let at = later + Duration::from_millis(u64::try_from(session).expect("small"));
            fallbacks.record(&key(session), GpuOutcome::Opened, at);
        }
        let end = later + Duration::from_secs(1);
        assert_eq!(fallbacks.outcome(&key(0), end), None);
        assert_eq!(
            fallbacks.outcome(&key(MAX_REMEMBERED), end),
            Some(GpuOutcome::Opened)
        );
    }
}
