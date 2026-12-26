//! `EpisodeFingerprintRepository`: the `episode_fingerprints` table, each
//! episode's audio fingerprints kept between runs of intro and credits
//! detection (ADR 0031, migration 0049), so a season with a new episode
//! decodes only that episode.

use std::collections::HashMap;

use chrono::DateTime;
use chrono::Utc;
use foxden_core::ItemId;
use sqlx::PgPool;
use uuid::Uuid;

use crate::Error;
use crate::value_filters;

/// An episode's fingerprints and the file state they were taken from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredFingerprints {
    pub item_id: ItemId,
    /// The episode's `date_modified` when they were taken.
    pub date_modified: DateTime<Utc>,
    /// Its run time then, which sets how long the parts are.
    pub run_time_ticks: i64,
    /// The opening part's points.
    pub start: Vec<u32>,
    /// The closing part's points.
    pub end: Vec<u32>,
    /// Where the closing part starts, in ticks.
    pub end_offset_ticks: i64,
}

impl StoredFingerprints {
    /// Whether they were taken from the file as it is now.
    #[must_use]
    pub fn is_current(&self, date_modified: DateTime<Utc>, run_time_ticks: Option<i64>) -> bool {
        self.date_modified == date_modified && run_time_ticks == Some(self.run_time_ticks)
    }
}

/// Reads and writes stored fingerprints.
#[derive(Debug, Clone, Copy)]
pub struct EpisodeFingerprintRepository<'pool> {
    pool: &'pool PgPool,
}

impl<'pool> EpisodeFingerprintRepository<'pool> {
    /// A repository using `pool`.
    #[must_use]
    pub const fn new(pool: &'pool PgPool) -> Self {
        Self { pool }
    }

    /// The stored fingerprints of those of `items` that have them.
    ///
    /// # Errors
    /// The query fails.
    pub async fn of_items(
        &self,
        items: &[ItemId],
    ) -> Result<HashMap<ItemId, StoredFingerprints>, Error> {
        let ids: Vec<Uuid> = value_filters::uuids(items);
        let rows = sqlx::query!(
            "SELECT item_id, date_modified, run_time_ticks, start_points, end_points,
                    end_offset_ticks
             FROM episode_fingerprints WHERE item_id = ANY($1)",
            &ids,
        )
        .fetch_all(self.pool)
        .await?;
        let mut found = HashMap::with_capacity(rows.len());
        for row in rows {
            let item_id = ItemId::from_uuid(row.item_id);
            found.insert(
                item_id,
                StoredFingerprints {
                    item_id,
                    date_modified: row.date_modified,
                    run_time_ticks: row.run_time_ticks,
                    start: points_from_bytes(&row.start_points),
                    end: points_from_bytes(&row.end_points),
                    end_offset_ticks: row.end_offset_ticks,
                },
            );
        }
        Ok(found)
    }

    /// Stores `fingerprints`, replacing the item's; nothing when the item
    /// is gone or its file changed since (`date_modified` differs).
    ///
    /// # Errors
    /// The query fails.
    pub async fn save(&self, fingerprints: &StoredFingerprints) -> Result<(), Error> {
        let start = points_to_bytes(&fingerprints.start);
        let end = points_to_bytes(&fingerprints.end);
        sqlx::query!(
            "INSERT INTO episode_fingerprints
                 (item_id, date_modified, run_time_ticks, start_points, end_points,
                  end_offset_ticks)
             SELECT id, $2::timestamptz, $3::bigint, $4::bytea, $5::bytea, $6::bigint
             FROM items WHERE id = $1 AND date_modified = $2
             ON CONFLICT (item_id) DO UPDATE SET
                 date_modified = EXCLUDED.date_modified,
                 run_time_ticks = EXCLUDED.run_time_ticks,
                 start_points = EXCLUDED.start_points,
                 end_points = EXCLUDED.end_points,
                 end_offset_ticks = EXCLUDED.end_offset_ticks",
            fingerprints.item_id.as_uuid(),
            fingerprints.date_modified,
            fingerprints.run_time_ticks,
            &start,
            &end,
            fingerprints.end_offset_ticks,
        )
        .execute(self.pool)
        .await?;
        Ok(())
    }
}

/// Points as stored: 32-bit little-endian.
fn points_to_bytes(points: &[u32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(points.len() * 4);
    for point in points {
        bytes.extend_from_slice(&point.to_le_bytes());
    }
    bytes
}

/// Stored points read back (a trailing partial point is dropped).
fn points_from_bytes(bytes: &[u8]) -> Vec<u32> {
    let mut points = Vec::with_capacity(bytes.len() / 4);
    let (whole, _partial) = bytes.as_chunks::<4>();
    for point in whole {
        points.push(u32::from_le_bytes(*point));
    }
    points
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn points_round_trip_as_little_endian() {
        let points = [0, 1, 0xDEAD_BEEF, u32::MAX];
        let bytes = points_to_bytes(&points);
        assert_eq!(bytes.len(), 16, "four bytes a point");
        assert_eq!(&bytes[8..12], &[0xEF, 0xBE, 0xAD, 0xDE], "little-endian");
        assert_eq!(points_from_bytes(&bytes), points, "read back");
        assert_eq!(
            points_from_bytes(&bytes[..15]),
            points[..3],
            "a partial point is dropped"
        );
    }
}
