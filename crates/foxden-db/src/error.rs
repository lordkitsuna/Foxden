//! Errors from foxden-db.

use thiserror::Error;

/// A database failure.
#[derive(Debug, Error)]
pub enum Error {
    /// Connecting or running a query failed.
    #[error("database error: {0}")]
    Sqlx(#[from] sqlx::Error),
    /// Applying the schema migrations failed.
    #[error("database migration failed: {0}")]
    Migrate(#[from] sqlx::migrate::MigrateError),
    /// A stored enum name is not a known variant (schema and code disagree).
    #[error("invalid stored value: {0}")]
    InvalidValue(#[from] foxden_core::UnknownName),
    /// A stored JSON document does not have the expected shape.
    #[error("invalid stored JSON: {0}")]
    Json(#[from] serde_json::Error),
}
