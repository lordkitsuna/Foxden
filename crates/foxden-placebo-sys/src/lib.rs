//! libplacebo for the GPU pipeline (ADR 0042): `ffi` holds
//! bindgen's bindings of the system library, generated at build time;
//! the rest wraps the handles we own so they are destroyed in order.

#![allow(unsafe_code)]

pub mod ffi;
mod placebo_error;
mod placebo_gpu;
mod placebo_log;

pub use placebo_error::PlaceboError;
pub use placebo_gpu::PlaceboGpu;
pub use placebo_gpu::cached_shaders;
pub use placebo_log::PlaceboLog;
pub use placebo_log::error_count;
