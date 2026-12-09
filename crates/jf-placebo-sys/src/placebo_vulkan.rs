//! `PlaceboVulkan`: a libplacebo Vulkan device and its `pl_gpu`.

use std::marker::PhantomData;

use crate::ffi;
use crate::placebo_error::PlaceboError;
use crate::placebo_log::PlaceboLog;

/// A `pl_vulkan`, destroyed on drop; it borrows the log it reports to.
#[derive(Debug)]
pub struct PlaceboVulkan<'log> {
    raw: ffi::pl_vulkan,
    log: PhantomData<&'log PlaceboLog>,
}

impl<'log> PlaceboVulkan<'log> {
    /// A device libplacebo creates itself on the first suitable GPU
    /// (its own instance included), with libplacebo's defaults.
    ///
    /// # Errors
    /// No usable Vulkan device (libplacebo logs why).
    pub fn create(log: &'log PlaceboLog) -> Result<Self, PlaceboError> {
        // SAFETY: the default parameters are libplacebo's own constant; the
        // log outlives the device (the borrow in `Self`).
        let raw = unsafe {
            ffi::pl_vulkan_create(log.as_raw(), &raw const ffi::pl_vulkan_default_params)
        };
        if raw.is_null() {
            return Err(PlaceboError {
                call: "pl_vulkan_create",
            });
        }
        Ok(Self {
            raw,
            log: PhantomData,
        })
    }

    /// The device's `pl_gpu`; it lives as long as `self`.
    #[must_use]
    pub fn gpu(&self) -> ffi::pl_gpu {
        // SAFETY: `raw` is a live `pl_vulkan`, so it may be read.
        unsafe { (*self.raw).gpu }
    }

    /// The Vulkan API version the device was created with.
    #[must_use]
    pub fn api_version(&self) -> u32 {
        // SAFETY: as in `gpu`.
        unsafe { (*self.raw).api_version }
    }
}

impl Drop for PlaceboVulkan<'_> {
    fn drop(&mut self) {
        // SAFETY: `raw` came from `pl_vulkan_create`; everything made from
        // its gpu borrows `self`, so none is left.
        unsafe { ffi::pl_vulkan_destroy(&raw mut self.raw) };
    }
}
