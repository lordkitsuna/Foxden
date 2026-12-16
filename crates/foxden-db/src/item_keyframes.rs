//! `ItemKeyframes`: a probed video's keyframe times (`item_keyframes`,
//! ADR 0019), saved for a batch of probed items and loaded for one item
//! when an HLS playlist is planned.

use foxden_core::ItemId;
use foxden_core::KeyframeData;
use serde_json::Value;
use serde_json::json;
use sqlx::PgConnection;
use sqlx::Postgres;
use sqlx::Transaction;
use uuid::Uuid;

use crate::Error;

/// What probing found of an item's keyframes; `None` replaces stored
/// keyframes with none (the file has no video or no index of them).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemKeyframes {
    pub item: ItemId,
    pub keyframes: Option<KeyframeData>,
}

/// Replaces the stored keyframes of every item in `batch`; returns how
/// many rows were deleted and written.
pub(crate) async fn save(
    transaction: &mut Transaction<'_, Postgres>,
    batch: &[&ItemKeyframes],
) -> Result<u64, Error> {
    let ids: Vec<Uuid> = batch.iter().map(|found| found.item.as_uuid()).collect();
    let mut written = sqlx::query!("DELETE FROM item_keyframes WHERE item_id = ANY($1)", &ids)
        .execute(&mut **transaction)
        .await?
        .rows_affected();
    let mut rows = Vec::new();
    for found in batch {
        if let Some(keyframes) = &found.keyframes {
            rows.push(json!({
                "item_id": found.item.as_uuid(),
                "total_duration_ticks": keyframes.total_duration_ticks,
                "keyframe_ticks": keyframes.keyframe_ticks,
            }));
        }
    }
    written += sqlx::query!(
        "INSERT INTO item_keyframes \
         SELECT * FROM jsonb_populate_recordset(NULL::item_keyframes, $1)",
        Value::Array(rows),
    )
    .execute(&mut **transaction)
    .await?
    .rows_affected();
    Ok(written)
}

/// The stored keyframes of `item`.
pub(crate) async fn load(
    connection: &mut PgConnection,
    item: ItemId,
) -> Result<Option<KeyframeData>, Error> {
    let row = sqlx::query!(
        "SELECT total_duration_ticks, keyframe_ticks FROM item_keyframes WHERE item_id = $1",
        item.as_uuid(),
    )
    .fetch_optional(connection)
    .await?;
    Ok(row.and_then(|row| KeyframeData::new(row.total_duration_ticks, row.keyframe_ticks)))
}
