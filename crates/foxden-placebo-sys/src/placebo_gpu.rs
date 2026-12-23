//! `PlaceboGpu`: a libplacebo Vulkan device with its renderer and the log
//! both report to, owned together so they are destroyed in order.

use std::sync::OnceLock;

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
        // Before any pass is made: libplacebo keeps compiled shaders only
        // in a cache, and a device is made per HLS segment.
        // SAFETY: `vulkan` is live; the cache lives for the process.
        unsafe { ffi::pl_gpu_set_cache((*vulkan).gpu, shared_cache()) };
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

/// The most compiled shaders kept: libplacebo never drops stale entries
/// itself.
const CACHE_BYTES: usize = 64 * 1024 * 1024;

/// The process's shader cache (`pl_cache`, safe to share between threads).
struct SharedCache(ffi::pl_cache);

// SAFETY: libplacebo documents `pl_cache` as thread-safe; it is never
// destroyed.
unsafe impl Send for SharedCache {}
// SAFETY: as above.
unsafe impl Sync for SharedCache {}

/// How many objects the process's shader cache holds.
#[must_use]
pub fn cached_shaders() -> usize {
    // SAFETY: the cache is live for the process and thread-safe.
    let objects = unsafe { ffi::pl_cache_objects(shared_cache()) };
    usize::try_from(objects).unwrap_or(0)
}

/// One cache for every device of the process, so a device made for the
/// next segment finds the shaders the last one compiled.
fn shared_cache() -> ffi::pl_cache {
    static CACHE: OnceLock<SharedCache> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            let params = ffi::pl_cache_params {
                max_total_size: CACHE_BYTES,
                ..Default::default()
            };
            // SAFETY: `params` lives for the call; creating never fails.
            SharedCache(unsafe { ffi::pl_cache_create(&raw const params) })
        })
        .0
}
