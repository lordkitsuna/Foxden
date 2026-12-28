//! `FallbackProbe`: how a scan probes a media file foxden-probe does not
//! read natively (`ProbeError::Unsupported`): with the server's ffprobe
//! (foxden-media's `FfprobeRunner`, ADR 0009). foxden-library cannot call
//! foxden-media itself (docs/architecture.md section 3.1), so the server
//! passes it in, as it does the `ProbeHook`.

use std::fmt;
use std::path::Path;
use std::sync::Arc;

use foxden_probe::ProbeResult;

/// The probe run, its error as text for the log.
type Probe = dyn Fn(&Path) -> Result<ProbeResult, String> + Send + Sync;

/// The probe for files the native one does not read.
#[derive(Clone)]
pub struct FallbackProbe {
    probe: Arc<Probe>,
}

impl FallbackProbe {
    /// A fallback running `probe` (blocking, on the scan's probing
    /// threads, several at once).
    pub fn new<E: fmt::Display>(
        probe: impl Fn(&Path) -> Result<ProbeResult, E> + Send + Sync + 'static,
    ) -> Self {
        Self {
            probe: Arc::new(move |path: &Path| probe(path).map_err(|error| error.to_string())),
        }
    }

    /// The file at `path` probed by the fallback.
    ///
    /// # Errors
    /// The fallback could not probe it (its error as text).
    pub fn probe(&self, path: &Path) -> Result<ProbeResult, String> {
        (self.probe)(path)
    }
}

impl fmt::Debug for FallbackProbe {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("FallbackProbe")
    }
}
