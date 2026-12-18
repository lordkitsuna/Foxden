//! `ServerWarnings`: problems found at startup that an administrator must
//! see (docs/architecture.md section 1: a missing ffmpeg). They are logged when found and
//! kept here for the dashboard (Phase 15 reads them through a `/foxden/`
//! route).

use std::sync::Mutex;
use std::sync::MutexGuard;

/// The warnings so far, oldest first.
#[derive(Debug, Default)]
pub struct ServerWarnings {
    warnings: Mutex<Vec<String>>,
}

impl ServerWarnings {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds `warning`, logging it.
    pub fn add(&self, warning: String) {
        tracing::warn!("{warning}");
        self.lock().push(warning);
    }

    /// Every warning so far.
    #[must_use]
    pub fn all(&self) -> Vec<String> {
        self.lock().clone()
    }

    fn lock(&self) -> MutexGuard<'_, Vec<String>> {
        self.warnings
            .lock()
            .expect("no code panics while holding the warnings")
    }
}
