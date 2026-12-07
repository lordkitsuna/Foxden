//! `IoPermits`: how many file operations (folder listings, NFO and image
//! reads, probes) a scan runs at once. One budget is shared by every
//! library scanned at the same time, so scanning libraries side by side
//! does not multiply the load on the disks; a library scanned alone gets
//! all of it.

use std::sync::Arc;

use tokio::sync::OwnedSemaphorePermit;
use tokio::sync::Semaphore;

/// A shared budget of file operations; clones share it.
#[derive(Debug, Clone)]
pub struct IoPermits {
    semaphore: Arc<Semaphore>,
}

impl IoPermits {
    /// A budget of `count` operations at once (at least 1).
    #[must_use]
    pub fn new(count: usize) -> Self {
        Self {
            semaphore: Arc::new(Semaphore::new(count.max(1))),
        }
    }

    /// Waits for a permit, held until dropped. Never hold one while
    /// waiting for another: the budget is shared.
    ///
    /// # Panics
    /// Never: the semaphore is never closed.
    pub async fn acquire(&self) -> OwnedSemaphorePermit {
        Arc::clone(&self.semaphore)
            .acquire_owned()
            .await
            .expect("the scan semaphore is never closed")
    }
}

impl Default for IoPermits {
    /// Eight operations at once.
    fn default() -> Self {
        Self::new(8)
    }
}
