//! `Database`: the connection pool, with the schema migrated.

use sqlx::PgPool;
use sqlx::migrate::Migrator;
use sqlx::postgres::PgPoolOptions;

use crate::ApiKeyRepository;
use crate::DeviceRepository;
use crate::Error;
use crate::ItemRepository;
use crate::UserRepository;

/// The embedded schema migrations (`crates/jf-db/migrations`).
pub static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

/// A migrated Postgres connection pool.
#[derive(Debug, Clone)]
pub struct Database {
    pool: PgPool,
}

impl Database {
    /// Connects to `database_url` with up to `max_connections` connections
    /// and applies pending migrations.
    ///
    /// # Errors
    /// The database is unreachable or a migration fails.
    pub async fn connect(database_url: &str, max_connections: u32) -> Result<Self, Error> {
        let pool = PgPoolOptions::new()
            .max_connections(max_connections)
            .connect(database_url)
            .await?;
        Self::from_pool(pool).await
    }

    /// Wraps an existing pool and applies pending migrations.
    ///
    /// # Errors
    /// A migration fails.
    pub async fn from_pool(pool: PgPool) -> Result<Self, Error> {
        MIGRATOR.run(&pool).await?;
        Ok(Self { pool })
    }

    /// The pool, for repositories.
    #[must_use]
    pub const fn pool(&self) -> &PgPool {
        &self.pool
    }

    /// Closes the pool, waiting for checked-out connections to return.
    pub async fn close(&self) {
        self.pool.close().await;
    }

    /// Item storage.
    #[must_use]
    pub const fn items(&self) -> ItemRepository<'_> {
        ItemRepository::new(&self.pool)
    }

    /// Device sessions.
    #[must_use]
    pub const fn devices(&self) -> DeviceRepository<'_> {
        DeviceRepository::new(&self.pool)
    }

    /// Users.
    #[must_use]
    pub const fn users(&self) -> UserRepository<'_> {
        UserRepository::new(&self.pool)
    }

    /// API keys.
    #[must_use]
    pub const fn api_keys(&self) -> ApiKeyRepository<'_> {
        ApiKeyRepository::new(&self.pool)
    }
}
