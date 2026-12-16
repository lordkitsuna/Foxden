//! `ProgressHook`: told how each library scan is getting on (the
//! server's `RefreshProgress` notifications; Jellyfin's
//! `ProviderManager.OnRefreshStart`/`OnRefreshProgress`/`OnRefreshComplete`
//! for a library folder).

use std::fmt;
use std::sync::Arc;

use foxden_core::ItemId;

/// A step of a library scan.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ScanProgress {
    /// The library's scan began.
    Started { library: ItemId },
    /// The share done so far, 0 to 100.
    Advanced { library: ItemId, percent: f64 },
    /// The scan ended, finished or failed.
    Completed { library: ItemId },
}

/// The work to run on each step; it must not block.
#[derive(Clone)]
pub struct ProgressHook {
    work: Arc<dyn Fn(ScanProgress) + Send + Sync>,
}

impl ProgressHook {
    /// A hook running `work`.
    pub fn new(work: impl Fn(ScanProgress) + Send + Sync + 'static) -> Self {
        Self {
            work: Arc::new(work),
        }
    }

    /// Runs the work on `step`.
    pub fn run(&self, step: ScanProgress) {
        (self.work)(step);
    }
}

impl fmt::Debug for ProgressHook {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ProgressHook")
    }
}
