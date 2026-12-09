//! `PlaceboGpu`: a libplacebo Vulkan device with its renderer and the log
//! both report to, owned together so they are destroyed in order.

use crate::ffi;
use crate::placebo_error::PlaceboError;
use crate::placebo_log::PlaceboLog;

/// A `pl_vulkan` and a `pl_renderer` on it. Dropping destroys the
/// renderer, then the device (an imported `VkDevice` itself stays), then
/// the log.
#[derive(Debug)]
pub struct PlaceboGpu {
    renderer: ffi::pl_renderer,
    vulkan: ffi::pl_vulkan,
    /// Last: the others report to it until they are gone.
    log: PlaceboLog,
}

impl PlaceboGpu {
    /// A device libplacebo creates itself on the first suitable GPU (its
    /// own instance included), with libplacebo's defaults.
    ///
    /// # Errors
    /// No usable Vulkan device, or no renderer (libplacebo logs why).
    pub fn create(log: PlaceboLog) -> Result<Self, PlaceboError> {
        // SAFETY: the default parameters are libplacebo's own constant; the
        // log outlives the device (dropped after it).
        let vulkan = unsafe {
            ffi::pl_vulkan_create(log.as_raw(), &raw const ffi::pl_vulkan_default_params)
        };
        Self::with_renderer(log, vulkan, "pl_vulkan_create")
    }

    /// Wraps a Vulkan device the caller made.
    ///
    /// # Errors
    /// libplacebo cannot use the device (it logs why), or no renderer.
    ///
    /// # Safety
    /// `params` must describe live Vulkan objects as libplacebo's
    /// `pl_vulkan_import` requires (the instance, physical and logical
    /// device, the enabled extensions and features, the queues), and the
    /// device must outlive the returned value.
    pub unsafe fn import(
        log: PlaceboLog,
        params: &ffi::pl_vulkan_import_params,
    ) -> Result<Self, PlaceboError> {
        // SAFETY: the caller vouches for `params`; the log outlives the
        // device.
        let vulkan = unsafe { ffi::pl_vulkan_import(log.as_raw(), params) };
        Self::with_renderer(log, vulkan, "pl_vulkan_import")
    }

    fn with_renderer(
        log: PlaceboLog,
        vulkan: ffi::pl_vulkan,
        call: &'static str,
    ) -> Result<Self, PlaceboError> {
        if vulkan.is_null() {
            return Err(PlaceboError { call });
        }
        let mut this = Self {
            renderer: std::ptr::null_mut(),
            vulkan,
            log,
        };
        // SAFETY: `vulkan` is a live device; its `gpu` lives as long.
        this.renderer = unsafe { ffi::pl_renderer_create(this.log.as_raw(), (*vulkan).gpu) };
        if this.renderer.is_null() {
            return Err(PlaceboError {
                call: "pl_renderer_create",
            });
        }
        Ok(this)
    }

    /// The device's `pl_gpu`, valid while `self` lives.
    #[must_use]
    pub fn gpu(&self) -> ffi::pl_gpu {
        // SAFETY: `vulkan` is live for `self`'s life.
        unsafe { (*self.vulkan).gpu }
    }

    /// The Vulkan API version the device uses.
    #[must_use]
    pub fn api_version(&self) -> u32 {
        // SAFETY: as `gpu`.
        unsafe { (*self.vulkan).api_version }
    }

    /// The renderer, valid while `self` lives.
    #[must_use]
    pub fn renderer(&self) -> ffi::pl_renderer {
        self.renderer
    }
}

impl Drop for PlaceboGpu {
    fn drop(&mut self) {
        // SAFETY: both handles are owned here and destroyed once, the
        // renderer before the device it uses; a null renderer (failed
        // creation) is ignored by libplacebo.
        unsafe {
            ffi::pl_renderer_destroy(&raw mut self.renderer);
            ffi::pl_vulkan_destroy(&raw mut self.vulkan);
        }
    }
}
