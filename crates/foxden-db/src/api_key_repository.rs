//! `ApiKeyRepository`: server API keys (Jellyfin's `ApiKey`).

use chrono::DateTime;
use chrono::Utc;
use sqlx::PgPool;

use crate::Error;

/// A stored API key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiKeyRecord {
    pub id: i64,
    pub name: String,
    pub access_token: String,
    pub date_created: DateTime<Utc>,
    pub date_last_activity: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy)]
pub struct ApiKeyRepository<'pool> {
    pool: &'pool PgPool,
}

impl<'pool> ApiKeyRepository<'pool> {
    #[must_use]
    pub const fn new(pool: &'pool PgPool) -> Self {
        Self { pool }
    }

    /// Stores a key.
    ///
    /// # Errors
    /// The query fails (e.g. the token is already used).
    pub async fn create(&self, name: &str, access_token: &str) -> Result<ApiKeyRecord, Error> {
        let record = sqlx::query_as!(
            ApiKeyRecord,
            "INSERT INTO api_keys (name, access_token) VALUES ($1, $2)
             RETURNING id, name, access_token, date_created, date_last_activity",
            name,
            access_token,
        )
        .fetch_one(self.pool)
        .await?;
        Ok(record)
    }

    /// The key with `token`.
    ///
    /// # Errors
    /// The query fails.
    pub async fn by_access_token(&self, token: &str) -> Result<Option<ApiKeyRecord>, Error> {
        let record = sqlx::query_as!(
            ApiKeyRecord,
            "SELECT id, name, access_token, date_created, date_last_activity
             FROM api_keys WHERE access_token = $1",
            token,
        )
        .fetch_optional(self.pool)
        .await?;
        Ok(record)
    }

    /// Every key, oldest first.
    ///
    /// # Errors
    /// The query fails.
    pub async fn list(&self) -> Result<Vec<ApiKeyRecord>, Error> {
        let records = sqlx::query_as!(
            ApiKeyRecord,
            "SELECT id, name, access_token, date_created, date_last_activity
             FROM api_keys ORDER BY id"
        )
        .fetch_all(self.pool)
        .await?;
        Ok(records)
    }

    /// Deletes the key with `token` (exact); none is fine.
    ///
    /// # Errors
    /// The query fails.
    pub async fn delete(&self, token: &str) -> Result<(), Error> {
        sqlx::query!("DELETE FROM api_keys WHERE access_token = $1", token)
            .execute(self.pool)
            .await?;
        Ok(())
    }
}
