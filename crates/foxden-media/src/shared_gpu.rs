//! `SharedGpu`: the Vulkan Video device GPU transcodes share, opened on
//! first use and kept.

use std::fmt;
use std::fmt::Formatter;
#[cfg(feature = "gpu")]
use std::sync::OnceLock;

#[cfg(feature = "gpu")]
use foxden_gpu::VideoDevice;

#[cfg(feature = "gpu")]
use crate::remux_error::RemuxError;

/// The device, opened by the first segment that needs it (the startup
/// probe only reads capabilities). Segments use it from any thread: each
/// makes its own GPU objects, and queue submissions take the device's
/// queue lock. Empty without the `gpu` feature.
#[derive(Default)]
pub struct SharedGpu {
    #[cfg(feature = "gpu")]
    device: OnceLock<Result<VideoDevice, String>>,
}

impl SharedGpu {
    /// A device not yet opened.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The device, opening it on first use.
    ///
    /// # Errors
    /// It could not be opened (the error is kept: later calls fail the
    /// same way without trying again).
    #[cfg(feature = "gpu")]
    pub fn device(&self) -> Result<&VideoDevice, RemuxError> {
        self.device
            .get_or_init(|| VideoDevice::open().map_err(|error| error.to_string()))
            .as_ref()
            .map_err(|error| RemuxError::Gpu(error.clone()))
    }

    /// How far opening got, for `Debug`.
    fn state(&self) -> &'static str {
        #[cfg(feature = "gpu")]
        match self.device.get() {
            None => "not opened",
            Some(Ok(_)) => "open",
            Some(Err(_)) => "failed",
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
