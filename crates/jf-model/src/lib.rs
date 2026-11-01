//! API wire DTOs and enums generated from the OpenAPI spec (L0).
//!
//! `generated/` is emitted by `cargo xtask gen-model` and committed;
//! `manual/` holds the hand-written parts (never generated).

pub mod generated;
pub mod manual;

pub use manual::datetime::JfDateTime;
pub use manual::error::Error;
pub use manual::guid::JfGuid;

#[cfg(test)]
mod tests;
