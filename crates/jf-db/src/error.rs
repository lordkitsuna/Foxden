//! Errors from jf-db.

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
}
