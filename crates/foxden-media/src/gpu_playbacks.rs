//! `GpuPlaybacks`: which GPU playbacks are being watched, so that one
//! reads ahead on a second lane only while it has the GPU to itself
//! (ADR 0078). With others playing, the GPU is busy anyway, and a second
//! lane each would only add encode sessions and memory.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::PoisonError;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::Instant;

/// A playback counts as watched this long after its last segment
/// request: a client fetches one every few seconds while playing, none
/// while paused.
const ACTIVE_WINDOW: Duration = Duration::from_secs(30);

/// One playback's place in [`GpuPlaybacks`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PlaybackId(u64);

/// The open GPU playbacks and when each last asked for a segment.
#[derive(Debug, Default)]
pub struct GpuPlaybacks {
    next: AtomicU64,
    last_used: Mutex<HashMap<PlaybackId, Instant>>,
}

impl GpuPlaybacks {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// A new playback, in use from `now`.
    pub fn join(&self, now: Instant) -> PlaybackId {
        let id = PlaybackId(self.next.fetch_add(1, Ordering::Relaxed));
        self.lock().insert(id, now);
        id
    }

    /// `id` asks for a segment at `now`; whether it has the GPU to
    /// itself (no other playback asked within the window).
    pub fn use_alone(&self, id: PlaybackId, now: Instant) -> bool {
        let mut last_used = self.lock();
        last_used.insert(id, now);
        Self::alone(&last_used, id, now)
    }

    /// Whether `id` has the GPU to itself at `now`.
    #[must_use]
    pub fn is_alone(&self, id: PlaybackId, now: Instant) -> bool {
        Self::alone(&self.lock(), id, now)
    }

    /// `id` has closed.
    pub fn leave(&self, id: PlaybackId) {
        self.lock().remove(&id);
    }

    fn alone(last_used: &HashMap<PlaybackId, Instant>, id: PlaybackId, now: Instant) -> bool {
        last_used.iter().all(|(other, used)| {
            *other == id || now.saturating_duration_since(*used) >= ACTIVE_WINDOW
        })
    }

    /// The table; a panic while holding it leaves only times behind.
    fn lock(&self) -> MutexGuard<'_, HashMap<PlaybackId, Instant>> {
        self.last_used
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;
    use std::time::Instant;

    use super::ACTIVE_WINDOW;
    use super::GpuPlaybacks;

    #[test]
    fn a_playback_is_alone_until_another_is_watched() {
        let playbacks = GpuPlaybacks::new();
        let start = Instant::now();
        let first = playbacks.join(start);
        assert!(playbacks.use_alone(first, start), "the only one");
        let second = playbacks.join(start + Duration::from_secs(1));
        assert!(!playbacks.use_alone(first, start + Duration::from_secs(2)));
        assert!(!playbacks.is_alone(second, start + Duration::from_secs(2)));
        // The second is paused: no requests for the window.
        let later = start + Duration::from_secs(1) + ACTIVE_WINDOW;
        assert!(
            playbacks.use_alone(first, later),
            "a paused one does not count"
        );
        playbacks.leave(first);
        assert!(playbacks.is_alone(second, start), "the first has closed");
    }
}
