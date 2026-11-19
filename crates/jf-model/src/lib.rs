//! API wire DTOs and enums generated from the OpenAPI spec (L0).
//!
//! `generated/` is emitted by `cargo xtask gen-model` and committed;
//! `manual/` holds the hand-written parts (never generated).

#[allow(
    clippy::struct_excessive_bools,
    reason = "wire DTOs mirror the Jellyfin API, whose settings objects carry many bools"
)]
pub mod generated;
mod manual;

pub use manual::error::Error;
pub use manual::jf_date_time::JfDateTime;
pub use manual::jf_guid::JfGuid;

#[cfg(test)]
mod tests;
