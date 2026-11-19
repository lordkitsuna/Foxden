//! Postgres via sqlx: migrations and repositories (L2).
//!
//! Targets PostgreSQL 19. The schema lives in `migrations/` and is embedded
//! into the binary; [`Database::connect`] applies pending migrations.

mod database;
mod error;

pub use database::Database;
pub use database::MIGRATOR;
pub use error::Error;
