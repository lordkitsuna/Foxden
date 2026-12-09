//! libplacebo for the GPU pipeline (PLAN Phase 16, ADR 0042): `ffi` holds
//! bindgen's bindings of the system library, generated at build time;
//! the rest wraps the handles we own so they are destroyed in order.

#![allow(unsafe_code)]

pub mod ffi;
mod placebo_error;
mod placebo_log;
mod placebo_vulkan;
mod renderer;

pub use placebo_error::PlaceboError;
pub use placebo_log::PlaceboLog;
pub use placebo_vulkan::PlaceboVulkan;
pub use renderer::Renderer;
