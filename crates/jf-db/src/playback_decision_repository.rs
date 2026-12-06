//! `PlaybackDecisionRepository`: the `playback_decisions` table (ADR
//! 0019), what each playback decision came to and why.

use chrono::DateTime;
use chrono::Utc;
use sqlx::PgPool;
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
        let rows = sqlx::query!(
            "SELECT id, play_session_id, user_id, device_id, item_id, media_source_id,
                    play_method, transcode_reasons, layers, bolder, decided_at
             FROM playback_decisions
             WHERE ($1::uuid IS NULL OR user_id = $1)
               AND ($2::text IS NULL OR device_id = $2)
               AND ($3::uuid IS NULL OR item_id = $3)
               AND ($4::text IS NULL OR play_session_id = $4)
             ORDER BY decided_at DESC, id DESC
             LIMIT $5",
            filter.user_id,
            filter.device_id,
            filter.item_id,
            filter.play_session_id,
            limit,
        )
        .fetch_all(self.pool)
        .await?;
        let mut decisions = Vec::with_capacity(rows.len());
        for row in rows {
            decisions.push(PlaybackDecision {
                id: row.id,
                decided_at: row.decided_at,
                decision: NewPlaybackDecision {
                    play_session_id: row.play_session_id,
                    user_id: row.user_id,
                    device_id: row.device_id,
                    item_id: row.item_id,
                    media_source_id: row.media_source_id,
                    play_method: row.play_method,
                    transcode_reasons: row.transcode_reasons,
                    layers: row.layers,
                    bolder: row.bolder,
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
