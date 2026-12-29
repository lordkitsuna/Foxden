//! `RustpipedAccountRepository`: the `rustpiped_accounts` table, users'
//! links to rustpiped (ADR 0010).

use chrono::DateTime;
use chrono::Utc;
use foxden_core::ItemId;
use sqlx::PgPool;
use uuid::Uuid;

use crate::Error;

/// A user's link to rustpiped.
#[derive(Clone, PartialEq, Eq)]
pub struct RustpipedAccount {
    pub user_id: Uuid,
    /// The user's rustpiped API key: a secret, never sent back.
    pub api_key: String,
    /// The owned library the subscriptions fill; `None` once deleted.
    pub library_id: Option<ItemId>,
    /// rustpiped's cursor after the last synced feed page.
    pub feed_cursor: Option<String>,
    pub linked_at: DateTime<Utc>,
    pub synced_at: Option<DateTime<Utc>>,
    /// The newest watch history entry read (P20.9g).
    pub history_pulled_at: Option<DateTime<Utc>>,
}

impl std::fmt::Debug for RustpipedAccount {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RustpipedAccount")
            .field("user_id", &self.user_id)
            .field("library_id", &self.library_id)
            .field("feed_cursor", &self.feed_cursor)
            .field("linked_at", &self.linked_at)
            .field("synced_at", &self.synced_at)
            .field("history_pulled_at", &self.history_pulled_at)
            .finish_non_exhaustive()
    }
}

/// A `rustpiped_accounts` row as read.
struct AccountRow {
    user_id: Uuid,
    api_key: String,
    library_id: Option<Uuid>,
    feed_cursor: Option<String>,
    linked_at: DateTime<Utc>,
    synced_at: Option<DateTime<Utc>>,
    history_pulled_at: Option<DateTime<Utc>>,
}

impl From<AccountRow> for RustpipedAccount {
    fn from(row: AccountRow) -> Self {
        Self {
            user_id: row.user_id,
            api_key: row.api_key,
            library_id: row.library_id.map(ItemId::from_uuid),
            feed_cursor: row.feed_cursor,
            linked_at: row.linked_at,
            synced_at: row.synced_at,
            history_pulled_at: row.history_pulled_at,
        }
    }
}

/// Account storage on top of a pool.
#[derive(Debug, Clone, Copy)]
pub struct RustpipedAccountRepository<'pool> {
    pool: &'pool PgPool,
}

impl<'pool> RustpipedAccountRepository<'pool> {
    /// A repository using `pool`.
    #[must_use]
    pub const fn new(pool: &'pool PgPool) -> Self {
        Self { pool }
    }

    /// The user's link, or `None`.
    ///
    /// # Errors
    /// The query fails.
    pub async fn get(&self, user_id: Uuid) -> Result<Option<RustpipedAccount>, Error> {
        let row = sqlx::query_as!(
            AccountRow,
            "SELECT user_id, api_key, library_id, feed_cursor, linked_at, synced_at, history_pulled_at
             FROM rustpiped_accounts WHERE user_id = $1",
            user_id,
        )
        .fetch_optional(self.pool)
        .await?;
        Ok(row.map(RustpipedAccount::from))
    }

    /// Links the user with `api_key`, filling `library_id`. A link made
    /// again (a new key) starts the feed over: the key may be another
    /// rustpiped user's.
    ///
    /// # Errors
    /// The query fails (an unknown user or library, an empty key).
    pub async fn link(
        &self,
        user_id: Uuid,
        api_key: &str,
        library_id: ItemId,
    ) -> Result<(), Error> {
        sqlx::query!(
            "INSERT INTO rustpiped_accounts (user_id, api_key, library_id) VALUES ($1, $2, $3)
             ON CONFLICT (user_id) DO UPDATE SET api_key = EXCLUDED.api_key,
                 library_id = EXCLUDED.library_id, feed_cursor = NULL, synced_at = NULL,
                 history_pulled_at = NULL, linked_at = now()",
            user_id,
            api_key,
            library_id.as_uuid(),
        )
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// The most next videos the user's tracked channels give the home
    /// screen's Next Up (ADR 0083); `None` when not linked.
    ///
    /// # Errors
    /// The query fails.
    pub async fn home_next_up_limit(&self, user_id: Uuid) -> Result<Option<u32>, Error> {
        let limit = sqlx::query_scalar!(
            "SELECT home_next_up_limit FROM rustpiped_accounts WHERE user_id = $1",
            user_id,
        )
        .fetch_optional(self.pool)
        .await?;
        Ok(limit.map(|limit| u32::try_from(limit).unwrap_or(0)))
    }

    /// Sets the user's [`Self::home_next_up_limit`] (at most 100);
    /// whether they are linked.
    ///
    /// # Errors
    /// The query fails (a limit past 100).
    pub async fn set_home_next_up_limit(&self, user_id: Uuid, limit: u32) -> Result<bool, Error> {
        let limit = i32::try_from(limit).unwrap_or(i32::MAX);
        let updated = sqlx::query!(
            "UPDATE rustpiped_accounts SET home_next_up_limit = $2 WHERE user_id = $1",
            user_id,
            limit,
        )
        .execute(self.pool)
        .await?;
        Ok(updated.rows_affected() > 0)
    }

    /// Removes the user's link; the link removed, or `None`.
    ///
    /// # Errors
    /// The query fails.
    pub async fn unlink(&self, user_id: Uuid) -> Result<Option<RustpipedAccount>, Error> {
        let row = sqlx::query_as!(
            AccountRow,
            "DELETE FROM rustpiped_accounts WHERE user_id = $1
             RETURNING user_id, api_key, library_id, feed_cursor, linked_at, synced_at,
                 history_pulled_at",
            user_id,
        )
        .fetch_optional(self.pool)
        .await?;
        Ok(row.map(RustpipedAccount::from))
    }

    /// Every link.
    ///
    /// # Errors
    /// The query fails.
    pub async fn all(&self) -> Result<Vec<RustpipedAccount>, Error> {
        let rows = sqlx::query_as!(
            AccountRow,
            "SELECT user_id, api_key, library_id, feed_cursor, linked_at, synced_at, history_pulled_at
             FROM rustpiped_accounts ORDER BY linked_at",
        )
        .fetch_all(self.pool)
        .await?;
        Ok(rows.into_iter().map(RustpipedAccount::from).collect())
    }

    /// Records a finished sync: the feed position to go on from and the
    /// newest history entry read, unless the link was made again
    /// meanwhile (its `linked_at` changed).
    ///
    /// # Errors
    /// The query fails.
    pub async fn record_sync(
        &self,
        account: &RustpipedAccount,
        feed_cursor: Option<&str>,
        synced_at: DateTime<Utc>,
        history_pulled_at: Option<DateTime<Utc>>,
    ) -> Result<(), Error> {
        sqlx::query!(
            "UPDATE rustpiped_accounts SET feed_cursor = $3, synced_at = $4,
                 history_pulled_at = COALESCE($5, history_pulled_at)
             WHERE user_id = $1 AND linked_at = $2",
            account.user_id,
            account.linked_at,
            feed_cursor,
            synced_at,
            history_pulled_at,
        )
        .execute(self.pool)
        .await?;
        Ok(())
    }
}
