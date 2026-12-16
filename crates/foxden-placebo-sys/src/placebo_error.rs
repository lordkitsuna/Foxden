//! `PlaceboError`: a libplacebo call that returned nothing.

/// A libplacebo constructor failed; libplacebo logs why (through
/// `PlaceboLog` into `tracing`).
#[derive(Debug, thiserror::Error)]
#[error("{call} failed (see libplacebo's log)")]
pub struct PlaceboError {
    /// The libplacebo function that failed.
    pub call: &'static str,
}
