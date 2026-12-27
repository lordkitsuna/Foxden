//! `ActivityLogRepository`: the `activity_log` table (Jellyfin's
//! `ActivityManager`): entries added, read newest first, cleaned by age.

use chrono::DateTime;
use chrono::Utc;
use sqlx::PgPool;
use uuid::Uuid;

use crate::Error;

/// An entry to add.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewActivity {
    pub name: String,
    pub overview: Option<String>,
    pub short_overview: Option<String>,
    /// `NotificationType` (or another kind) as text.
    pub kind: String,
    /// The empty id for none.
    pub user_id: Uuid,
    pub item_id: Option<String>,
    /// .NET `LogLevel` name (`Information`, `Warning`, `Error`, ...).
    pub severity: String,
}

/// A stored entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivityEntry {
    pub id: i64,
    pub name: String,
    pub overview: Option<String>,
    pub short_overview: Option<String>,
    pub kind: String,
    pub user_id: Uuid,
    pub item_id: Option<String>,
    pub date_created: DateTime<Utc>,
    pub severity: String,
}

/// `ActivityLogQuery`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ActivityQuery {
    pub start_index: i64,
    pub limit: i64,
    pub min_date: Option<DateTime<Utc>>,
    /// Entries with (true) or without (false) a user.
    pub has_user_id: Option<bool>,
}

/// A page of entries and how many match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivityPage {
    pub entries: Vec<ActivityEntry>,
    pub total: i64,
}

/// Reads and writes the activity log.
#[derive(Debug, Clone, Copy)]
pub struct ActivityLogRepository<'pool> {
    pool: &'pool PgPool,
}

impl<'pool> ActivityLogRepository<'pool> {
    /// A repository using `pool`.
    #[must_use]
    pub const fn new(pool: &'pool PgPool) -> Self {
        Self { pool }
    }

    /// Adds `entry`, dated now; the stored entry.
    ///
    /// # Errors
    /// The query fails.
    pub async fn create(&self, entry: &NewActivity) -> Result<ActivityEntry, Error> {
        let stored = sqlx::query_as!(
            ActivityEntry,
            r#"INSERT INTO activity_log
                   (name, overview, short_overview, type, user_id, item_id, severity)
               VALUES ($1, $2, $3, $4, $5, $6, $7)
               RETURNING id, name, overview, short_overview, type AS kind, user_id, item_id,
                         date_created, severity"#,
            entry.name,
            entry.overview,
            entry.short_overview,
            entry.kind,
            entry.user_id,
            entry.item_id,
            entry.severity,
        )
        .fetch_one(self.pool)
        .await?;
        Ok(stored)
    }

    /// `GetPagedResultAsync`: newest first.
    ///
    /// # Errors
    /// The query fails.
    pub async fn page(&self, query: ActivityQuery) -> Result<ActivityPage, Error> {
        let nil = Uuid::nil();
        let rows = sqlx::query!(
            r#"SELECT id, name, overview, short_overview, type AS kind, user_id, item_id,
                      date_created, severity, count(*) OVER () AS "total!"
               FROM activity_log
               WHERE ($1::timestamptz IS NULL OR date_created >= $1)
                 AND ($2::boolean IS NULL OR (user_id <> $3) = $2)
               ORDER BY date_created DESC, id DESC
               OFFSET $4 LIMIT $5"#,
            query.min_date,
            query.has_user_id,
            nil,
            query.start_index,
            query.limit,
        )
        .fetch_all(self.pool)
        .await?;
        let mut total = 0;
        let mut entries = Vec::with_capacity(rows.len());
        for row in rows {
            total = row.total;
            entries.push(ActivityEntry {
                id: row.id,
                name: row.name,
                overview: row.overview,
                short_overview: row.short_overview,
                kind: row.kind,
                user_id: row.user_id,
                item_id: row.item_id,
                date_created: row.date_created,
                severity: row.severity,
            });
        }
        // No rows carry the count: a page past the end, or `limit=0`
        // (Jellyfin counts every match then too).
        if entries.is_empty() {
            total = self.count(query).await?;
        }
        Ok(ActivityPage { entries, total })
    }

    /// How many entries match, for a page without rows.
    async fn count(&self, query: ActivityQuery) -> Result<i64, Error> {
        let nil = Uuid::nil();
        let total = sqlx::query_scalar!(
            r#"SELECT count(*) AS "total!" FROM activity_log
               WHERE ($1::timestamptz IS NULL OR date_created >= $1)
                 AND ($2::boolean IS NULL OR (user_id <> $3) = $2)"#,
            query.min_date,
            query.has_user_id,
            nil,
        )
        .fetch_one(self.pool)
        .await?;
        Ok(total)
    }

    /// `CleanAsync`: removes the entries dated `before` or earlier; how
    /// many.
    ///
    /// # Errors
    /// The query fails.
    pub async fn clean(&self, before: DateTime<Utc>) -> Result<u64, Error> {
        let removed = sqlx::query!("DELETE FROM activity_log WHERE date_created <= $1", before)
            .execute(self.pool)
            .await?;
        Ok(removed.rows_affected())
    }
}
