//! `PlaybackDecisionRepository`: the `playback_decisions` table (ADR
//! 0019), what each playback decision came to and why.

use chrono::DateTime;
use chrono::Utc;
use sqlx::PgPool;
use sqlx::Postgres;
use sqlx::QueryBuilder;
use uuid::Uuid;

use crate::Error;

/// How long decisions are kept.
pub const DECISION_RETENTION_DAYS: i32 = 30;

/// A decision to store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewPlaybackDecision {
    pub play_session_id: String,
    pub user_id: Uuid,
    pub device_id: Option<String>,
    pub item_id: Uuid,
    pub media_source_id: String,
    pub play_method: String,
    pub transcode_reasons: Vec<String>,
    pub layers: Vec<String>,
    /// The bolder layers taken, as `Layer:characteristic` (safe retry).
    pub bolder: Vec<String>,
}

/// A stored decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybackDecision {
    pub id: i64,
    pub decided_at: DateTime<Utc>,
    pub decision: NewPlaybackDecision,
}

/// Which decisions to list (all given filters apply).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DecisionFilter {
    pub user_id: Option<Uuid>,
    pub device_id: Option<String>,
    pub item_id: Option<Uuid>,
    pub play_session_id: Option<String>,
}

/// Reads and writes playback decisions.
#[derive(Debug, Clone, Copy)]
pub struct PlaybackDecisionRepository<'pool> {
    pool: &'pool PgPool,
}

impl<'pool> PlaybackDecisionRepository<'pool> {
    /// A repository using `pool`.
    #[must_use]
    pub const fn new(pool: &'pool PgPool) -> Self {
        Self { pool }
    }

    /// Stores `decisions` and drops those older than the retention.
    ///
    /// # Errors
    /// A query fails.
    pub async fn record(&self, decisions: &[NewPlaybackDecision]) -> Result<(), Error> {
        if decisions.is_empty() {
            return Ok(());
        }
        let rows = serde_json::Value::Array(decisions.iter().map(row_json).collect());
        let mut transaction = self.pool.begin().await?;
        // A record for the dashboard and the safe retry, written on every
        // PlaybackInfo: the answer does not wait for the disk to flush it
        // (7 to 14 ms here). A crash loses at most the last fraction of a
        // second of records, never consistency.
        sqlx::query!("SET LOCAL synchronous_commit = off")
            .execute(&mut *transaction)
            .await?;
        sqlx::query!(
            "INSERT INTO playback_decisions (play_session_id, user_id, device_id, item_id,
                 media_source_id, play_method, transcode_reasons, layers, bolder)
             SELECT play_session_id, user_id, device_id, item_id, media_source_id, play_method,
                    transcode_reasons, layers, bolder
             FROM jsonb_to_recordset($1::jsonb) AS row(play_session_id text, user_id uuid,
                 device_id text, item_id uuid, media_source_id text, play_method text,
                 transcode_reasons text[], layers text[], bolder text[])",
            rows,
        )
        .execute(&mut *transaction)
        .await?;
        sqlx::query!(
            "DELETE FROM playback_decisions WHERE decided_at < now() - make_interval(days => $1)",
            DECISION_RETENTION_DAYS,
        )
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(())
    }

    /// The newest decisions matching `filter`, at most `limit`.
    ///
    /// # Errors
    /// The query fails.
    pub async fn list(
        &self,
        filter: &DecisionFilter,
        limit: i64,
    ) -> Result<Vec<PlaybackDecision>, Error> {
        use sqlx::Row;

        // Only the filters given: with `$n IS NULL OR ...` a generic plan
        // walks every decision by date (the safe retry asks during
        // playback, by device and item).
        let mut sql = QueryBuilder::<Postgres>::new(
            "SELECT id, play_session_id, user_id, device_id, item_id, media_source_id, \
             play_method, transcode_reasons, layers, bolder, decided_at \
             FROM playback_decisions WHERE true",
        );
        if let Some(user) = filter.user_id {
            sql.push(" AND user_id = ").push_bind(user);
        }
        if let Some(device) = &filter.device_id {
            sql.push(" AND device_id = ").push_bind(device);
        }
        if let Some(item) = filter.item_id {
            sql.push(" AND item_id = ").push_bind(item);
        }
        if let Some(session) = &filter.play_session_id {
            sql.push(" AND play_session_id = ").push_bind(session);
        }
        sql.push(" ORDER BY decided_at DESC, id DESC LIMIT ")
            .push_bind(limit);
        let rows = sql.build().fetch_all(self.pool).await?;
        let mut decisions = Vec::with_capacity(rows.len());
        for row in rows {
            decisions.push(PlaybackDecision {
                id: row.try_get("id")?,
                decided_at: row.try_get("decided_at")?,
                decision: NewPlaybackDecision {
                    play_session_id: row.try_get("play_session_id")?,
                    user_id: row.try_get("user_id")?,
                    device_id: row.try_get("device_id")?,
                    item_id: row.try_get("item_id")?,
                    media_source_id: row.try_get("media_source_id")?,
                    play_method: row.try_get("play_method")?,
                    transcode_reasons: row.try_get("transcode_reasons")?,
                    layers: row.try_get("layers")?,
                    bolder: row.try_get("bolder")?,
                },
            });
        }
        Ok(decisions)
    }
}

/// A decision as a `jsonb_to_recordset` row.
fn row_json(decision: &NewPlaybackDecision) -> serde_json::Value {
    serde_json::json!({
        "play_session_id": decision.play_session_id,
        "user_id": decision.user_id,
        "device_id": decision.device_id,
        "item_id": decision.item_id,
        "media_source_id": decision.media_source_id,
        "play_method": decision.play_method,
        "transcode_reasons": decision.transcode_reasons,
        "layers": decision.layers,
        "bolder": decision.bolder,
    })
}
