//! `ChangeBatcher`: collects changes until none has come for a while, as
//! Jellyfin's notifiers do with a timer each change pushes back
//! (`UserDataChangeNotifier`, `LibraryChangedNotifier`).

use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::PoisonError;
use std::time::Duration;

use tokio::sync::Notify;
use tokio::time::Instant;

/// The changes since the last batch was taken.
#[derive(Debug)]
struct Pending<B> {
    batch: B,
    /// When the batch is due; none while it is empty.
    due: Option<Instant>,
}

/// A batch of changes, due `delay` after the latest one.
#[derive(Debug)]
pub struct ChangeBatcher<B> {
    pending: Mutex<Pending<B>>,
    added: Notify,
}

impl<B: Default> Default for ChangeBatcher<B> {
    fn default() -> Self {
        Self {
            pending: Mutex::new(Pending {
                batch: B::default(),
                due: None,
            }),
            added: Notify::new(),
        }
    }
}

impl<B: Default> ChangeBatcher<B> {
    fn lock(&self) -> MutexGuard<'_, Pending<B>> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Adds a change; the batch is due `delay` from now (`Timer.Change`).
    pub fn add(&self, delay: Duration, change: impl FnOnce(&mut B)) {
        {
            let mut pending = self.lock();
            change(&mut pending.batch);
            pending.due = Some(Instant::now() + delay);
        }
        self.added.notify_one();
    }

    /// Waits until a batch is due, then takes it.
    pub async fn next(&self) -> B {
        loop {
            let due = self.lock().due;
            match due {
                None => self.added.notified().await,
                Some(due) if Instant::now() >= due => {
                    let mut pending = self.lock();
                    // A change may have come since the check.
                    if pending.due.is_some_and(|due| Instant::now() >= due) {
                        pending.due = None;
                        return std::mem::take(&mut pending.batch);
                    }
                }
                Some(due) => {
                    tokio::select! {
                        () = tokio::time::sleep_until(due) => {}
                        () = self.added.notified() => {}
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::time::Instant;

    use super::ChangeBatcher;

    #[tokio::test]
    async fn a_batch_is_due_after_the_latest_change() {
        let batcher: ChangeBatcher<Vec<u32>> = ChangeBatcher::default();
        let delay = Duration::from_millis(60);
        let start = Instant::now();
        batcher.add(delay, |batch| batch.push(1));
        tokio::time::sleep(Duration::from_millis(30)).await;
        batcher.add(delay, |batch| batch.push(2));
        assert_eq!(batcher.next().await, [1, 2], "one batch");
        assert!(start.elapsed() >= Duration::from_millis(90), "pushed back");
        batcher.add(Duration::ZERO, |batch| batch.push(3));
        assert_eq!(batcher.next().await, [3], "the next batch");
    }
}
