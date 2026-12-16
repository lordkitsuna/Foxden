//! `ChangeHook`: told what each library scan changed (the server's
//! `LibraryChanged` notifications).

use std::fmt;
use std::sync::Arc;

use crate::scan::LibraryChanges;

/// The work to run after a scan that changed items.
#[derive(Clone)]
pub struct ChangeHook {
    work: Arc<dyn Fn(&LibraryChanges) + Send + Sync>,
}

impl ChangeHook {
    /// A hook running `work`, which must not block.
    pub fn new(work: impl Fn(&LibraryChanges) + Send + Sync + 'static) -> Self {
        Self {
            work: Arc::new(work),
        }
    }

    /// Runs the work on `changes`.
    pub fn run(&self, changes: &LibraryChanges) {
        (self.work)(changes);
    }
}

impl fmt::Debug for ChangeHook {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ChangeHook")
    }
}
