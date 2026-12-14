//! `PlaceboLog`: a libplacebo log that forwards its messages to
//! `tracing` (target `libplacebo`).

use std::ffi::CStr;
use std::ffi::c_char;
use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;

use crate::ffi;
use crate::placebo_error::PlaceboError;

/// Errors libplacebo logged in this process. Some failures (a failed
/// validation) are only logged: the call goes on and returns success.
static ERRORS: AtomicU64 = AtomicU64::new(0);

/// How many errors libplacebo has logged in this process (tests check
/// that a render logged none).
#[must_use]
pub fn error_count() -> u64 {
    ERRORS.load(Ordering::Relaxed)
}

/// A `pl_log`, destroyed on drop.
#[derive(Debug)]
pub struct PlaceboLog {
    raw: ffi::pl_log,
}

// SAFETY: libplacebo documents `pl_log` as thread-safe.
unsafe impl Send for PlaceboLog {}
// SAFETY: as above.
unsafe impl Sync for PlaceboLog {}

impl PlaceboLog {
    /// A log passing warnings and errors on (`info` and below are
    /// noisy, and higher levels make libplacebo do extra work).
    ///
    /// # Errors
    /// libplacebo could not allocate it.
    pub fn new() -> Result<Self, PlaceboError> {
        let params = ffi::pl_log_params {
            log_cb: Some(forward),
            log_priv: ptr::null_mut(),
            log_level: ffi::pl_log_level::PL_LOG_WARN,
        };
        // SAFETY: `params` lives for the call; the callback is a plain
        // function that ignores its private pointer.
        let raw = unsafe { ffi::pl_log_create(ffi::PL_API_VER as i32, &raw const params) };
        if raw.is_null() {
            return Err(PlaceboError {
                call: "pl_log_create",
            });
        }
        Ok(Self { raw })
    }

    /// The handle, for libplacebo calls; it lives as long as `self`.
    #[must_use]
    pub fn as_raw(&self) -> ffi::pl_log {
        self.raw
    }
}

impl Drop for PlaceboLog {
    fn drop(&mut self) {
        // SAFETY: `raw` came from `pl_log_create` and every object made
        // with it borrows `self`, so none is left.
        unsafe { ffi::pl_log_destroy(&raw mut self.raw) };
    }
}

/// The log callback: one message, without a trailing newline.
extern "C" fn forward(_private: *mut c_void, level: ffi::pl_log_level, message: *const c_char) {
    if message.is_null() {
        return;
    }
    // SAFETY: libplacebo passes a NUL-terminated string that lives for
    // the call.
    let message = unsafe { CStr::from_ptr(message) }.to_string_lossy();
    match level {
        ffi::pl_log_level::PL_LOG_FATAL | ffi::pl_log_level::PL_LOG_ERR => {
            ERRORS.fetch_add(1, Ordering::Relaxed);
            tracing::error!(target: "libplacebo", "{message}");
        }
        ffi::pl_log_level::PL_LOG_WARN => tracing::warn!(target: "libplacebo", "{message}"),
        ffi::pl_log_level::PL_LOG_INFO => tracing::info!(target: "libplacebo", "{message}"),
        _ => tracing::debug!(target: "libplacebo", "{message}"),
    }
}
