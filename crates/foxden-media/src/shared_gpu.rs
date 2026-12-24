//! `SharedGpu`: the Vulkan Video device GPU transcodes share, opened on
//! first use and kept until it is lost.

use std::fmt;
use std::fmt::Formatter;
#[cfg(feature = "gpu")]
use std::sync::Arc;
#[cfg(feature = "gpu")]
use std::sync::Mutex;
#[cfg(feature = "gpu")]
use std::sync::PoisonError;
#[cfg(feature = "gpu")]
use std::time::Duration;
#[cfg(feature = "gpu")]
use std::time::Instant;

#[cfg(feature = "gpu")]
use foxden_gpu::VideoDevice;

#[cfg(feature = "gpu")]
use crate::remux_error::RemuxError;

/// The device, opened by the first segment that needs it (the startup
/// probe only reads capabilities). Segments use it from any thread: each
/// makes its own GPU objects, and queue submissions take the device's
/// queue lock. A device lost (a driver reset) is opened again for the
/// next segment; those still holding the old one finish with it. A
/// failed open is tried again after `RETRY_AFTER`. Empty without the
/// `gpu` feature.
#[derive(Default)]
pub struct SharedGpu {
    #[cfg(feature = "gpu")]
    device: Mutex<Option<Opened>>,
}

/// How long a failed open is kept before the next segment tries again:
/// a transient failure (the driver busy resetting, memory short) must
/// not leave GPU transcoding off until a restart.
#[cfg(feature = "gpu")]
const RETRY_AFTER: Duration = Duration::from_secs(30);

/// An attempt to open the device at `at`, and the device losses counted
/// then.
#[cfg(feature = "gpu")]
struct Opened {
    device: Result<Arc<VideoDevice>, String>,
    losses: u64,
    at: Instant,
}

#[cfg(feature = "gpu")]
impl Opened {
    /// Whether to open again at `now`, `losses` counted: the device was
    /// lost since, or opening failed a while ago.
    fn is_stale(&self, losses: u64, now: Instant) -> bool {
        match &self.device {
            Ok(_) => self.losses != losses,
            Err(_) => now.saturating_duration_since(self.at) >= RETRY_AFTER,
        }
    }
}

impl SharedGpu {
    /// A device not yet opened.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The device, opening it on first use and after it was lost.
    ///
    /// # Errors
    /// It could not be opened (the error is kept: later calls fail the
    /// same way without trying again for `RETRY_AFTER`).
    #[cfg(feature = "gpu")]
    pub fn device(&self) -> Result<Arc<VideoDevice>, RemuxError> {
        let losses = foxden_gpu::device_losses();
        let now = Instant::now();
        let mut opened = self.device.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(stale) = opened.as_ref()
            && stale.is_stale(losses, now)
        {
            if stale.device.is_ok() {
                tracing::warn!("the GPU device was lost; opening it again");
            }
            *opened = None;
        }
        let opened = opened.get_or_insert_with(|| Opened {
            device: VideoDevice::open()
                .map(Arc::new)
                .map_err(|error| error.to_string()),
            losses,
            at: now,
        });
        opened
            .device
            .as_ref()
            .map(Arc::clone)
            .map_err(|error| RemuxError::Gpu(error.clone()))
    }

    /// How far opening got, for `Debug`.
    fn state(&self) -> &'static str {
        #[cfg(feature = "gpu")]
        match self
            .device
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map(|opened| opened.device.is_ok())
        {
            None => "not opened",
            Some(true) => "open",
            Some(false) => "failed",
        }
        #[cfg(not(feature = "gpu"))]
        "not built in"
    }
}

impl fmt::Debug for SharedGpu {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SharedGpu")
            .field("device", &self.state())
            .finish()
    }
}

#[cfg(all(test, feature = "gpu"))]
mod tests {
    use std::time::Duration;
    use std::time::Instant;

    use super::Opened;
    use super::RETRY_AFTER;

    #[test]
    fn a_failed_gpu_open_is_tried_again_later() {
        let at = Instant::now();
        let failed = Opened {
            device: Err("no device".to_owned()),
            losses: 0,
            at,
        };
        assert!(
            !failed.is_stale(0, at + Duration::from_secs(1)),
            "kept for a while"
        );
        assert!(failed.is_stale(0, at + RETRY_AFTER), "then tried again");
    }
}
