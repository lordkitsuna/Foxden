//! `ProbeHook`: work on each media file newly probed natively (not on
//! ffprobe's answers, `FallbackProbe`), run on its probing thread right
//! after the probe, while the file's pages are fresh. The
//! server extracts embedded text subtitles there (ADR 0021); foxden-library
//! cannot call foxden-media itself (docs/architecture.md section 3.1), so the server passes it
//! in.

use std::fmt;
use std::path::Path;
use std::sync::Arc;

use foxden_core::ItemId;
use foxden_probe::ProbeResult;

/// A media file just probed.
#[derive(Debug, Clone, Copy)]
pub struct ProbedMedia<'a> {
    /// The item, whose id is also its media source's.
    pub item: ItemId,
    /// The file.
    pub path: &'a Path,
    /// What foxden-probe read from it.
    pub result: &'a ProbeResult,
}

/// The work to run on each probed file.
#[derive(Clone)]
pub struct ProbeHook {
    work: Arc<dyn Fn(&ProbedMedia<'_>) + Send + Sync>,
}

impl ProbeHook {
    /// A hook running `work` (on blocking threads, several at once).
    pub fn new(work: impl Fn(&ProbedMedia<'_>) + Send + Sync + 'static) -> Self {
        Self {
            work: Arc::new(work),
        }
    }

    /// Runs the work on `probed`.
    pub fn run(&self, probed: &ProbedMedia<'_>) {
        (self.work)(probed);
    }
}

impl fmt::Debug for ProbeHook {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ProbeHook")
    }
}
