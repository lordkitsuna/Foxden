//! Errors for foxden-model types.

use thiserror::Error;

/// Errors produced by foxden-model types.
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
    /// A GUID string that could not be parsed.
    #[error("invalid guid {value:?}")]
    GuidParse {
        /// The value that was received.
        value: String,
        /// The underlying parse error.
        #[source]
        source: uuid::Error,
    },
    /// A date/time string that could not be parsed.
    #[error("invalid date-time {value:?}")]
    DateTimeParse {
        /// The value that was received.
        value: String,
        /// The underlying parse error.
        #[source]
        source: chrono::ParseError,
    },
}
