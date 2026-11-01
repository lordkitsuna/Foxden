//! Errors for jf-model types.

use thiserror::Error;

/// Errors produced by jf-model types.
#[derive(Debug, PartialEq, Error)]
pub enum Error {
    /// A string enum value that is not one of the spec variants.
    #[error("unknown variant {value:?} for {type_name}")]
    UnknownVariant {
        /// Name of the enum type.
        type_name: &'static str,
        /// The value that was received.
        value: String,
    },
}
