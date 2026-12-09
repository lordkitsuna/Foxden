//! `Renderer`: a libplacebo renderer (`pl_render_image`'s state: shader
//! cache, intermediate textures, peak detection).

use std::marker::PhantomData;

use crate::ffi;
use crate::placebo_error::PlaceboError;
use crate::placebo_log::PlaceboLog;
use crate::placebo_vulkan::PlaceboVulkan;

/// A `pl_renderer`, destroyed on drop; it borrows its device.
#[derive(Debug)]
pub struct Renderer<'gpu> {
    raw: ffi::pl_renderer,
    gpu: PhantomData<&'gpu PlaceboVulkan<'gpu>>,
}

impl<'gpu> Renderer<'gpu> {
    /// A renderer on `vulkan`'s GPU, logging to `log`.
    ///
    /// # Errors
    /// libplacebo could not create it.
    pub fn new(
        log: &'gpu PlaceboLog,
        vulkan: &'gpu PlaceboVulkan<'gpu>,
    ) -> Result<Self, PlaceboError> {
        // SAFETY: both handles are live and outlive the renderer (the
        // borrows in `Self`).
        let raw = unsafe { ffi::pl_renderer_create(log.as_raw(), vulkan.gpu()) };
        if raw.is_null() {
            return Err(PlaceboError {
                call: "pl_renderer_create",
            });
        }
        Ok(Self {
            raw,
            gpu: PhantomData,
        })
    }

    /// The handle, for `pl_render_image`; it lives as long as `self`.
    #[must_use]
    pub fn as_raw(&self) -> ffi::pl_renderer {
        self.raw
    }
}

impl Drop for Renderer<'_> {
    fn drop(&mut self) {
        // SAFETY: `raw` came from `pl_renderer_create` and is not used
        // after this.
        unsafe { ffi::pl_renderer_destroy(&raw mut self.raw) };
    }
}
