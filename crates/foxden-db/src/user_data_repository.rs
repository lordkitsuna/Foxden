//! `UserDataRepository`: the `user_data` table, one row per user and user
//! data key (Jellyfin's `UserData` with its `CustomDataKey`).

use chrono::DateTime;
use chrono::Utc;
use foxden_core::UserItemData;
use foxden_core::UserRating;
use sqlx::PgPool;
use uuid::Uuid;

use crate::Error;

/// A `user_data` row as read.
struct UserDataRow {
    data_key: String,
    played: bool,
    play_count: i32,
    playback_position_ticks: i64,
    last_played_date: Option<DateTime<Utc>>,
    is_favorite: bool,
    rating: Option<f64>,
    audio_stream_index: Option<i32>,
    subtitle_stream_index: Option<i32>,
}

impl From<UserDataRow> for UserItemData {
    fn from(row: UserDataRow) -> Self {
        Self {
            key: row.data_key,
            // A stored rating outside 0-10 can only come from outside the
            // server; it reads as no rating.
            rating: row
                .rating
                .and_then(|rating| UserRating::try_new(rating).ok()),
            playback_position_ticks: row.playback_position_ticks,
            play_count: row.play_count,
            is_favorite: row.is_favorite,
            last_played_date: row.last_played_date,
            played: row.played,
            audio_stream_index: row.audio_stream_index,
            subtitle_stream_index: row.subtitle_stream_index,
        }
    }
}

/// User data storage on top of a pool.
#[derive(Debug, Clone, Copy)]
pub struct UserDataRepository<'pool> {
    pool: &'pool PgPool,
}

impl<'pool> UserDataRepository<'pool> {
    /// A repository using `pool`.
    #[must_use]
    pub const fn new(pool: &'pool PgPool) -> Self {
        Self { pool }
    }

    /// `user`'s data under `key`, or `None` when nothing was recorded.
    ///
    /// # Errors
    /// The query fails.
    pub async fn get(&self, user: Uuid, key: &str) -> Result<Option<UserItemData>, Error> {
        let row = sqlx::query_as!(
            UserDataRow,
            "SELECT data_key, played, play_count, playback_position_ticks, last_played_date,
                    is_favorite, rating, audio_stream_index, subtitle_stream_index
             FROM user_data WHERE user_id = $1 AND data_key = $2",
            user,
            key,
        )
        .fetch_optional(self.pool)
        .await?;
        Ok(row.map(UserItemData::from))
    }

    /// `user`'s data under each of `keys` that has any.
    ///
    /// # Errors
    /// The query fails.
    pub async fn get_many(&self, user: Uuid, keys: &[String]) -> Result<Vec<UserItemData>, Error> {
        let rows = sqlx::query_as!(
            UserDataRow,
            "SELECT data_key, played, play_count, playback_position_ticks, last_played_date,
                    is_favorite, rating, audio_stream_index, subtitle_stream_index
             FROM user_data WHERE user_id = $1 AND data_key = ANY($2)",
            user,
            keys,
        )
        .fetch_all(self.pool)
        .await?;
        Ok(rows.into_iter().map(UserItemData::from).collect())
    }

    /// Stores `data` for `user` under `data.key`, replacing what was there
    /// and clearing any retention date (an item uses the key again).
    ///
    /// # Errors
    /// The query fails (e.g. the user does not exist).
    pub async fn save(&self, user: Uuid, data: &UserItemData) -> Result<(), Error> {
        sqlx::query!(
            "INSERT INTO user_data (user_id, data_key, played, play_count,
                 playback_position_ticks, last_played_date, is_favorite, rating, likes,
                 audio_stream_index, subtitle_stream_index, retention_date)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, NULL)
             ON CONFLICT (user_id, data_key) DO UPDATE SET
                 played = EXCLUDED.played,
                 play_count = EXCLUDED.play_count,
                 playback_position_ticks = EXCLUDED.playback_position_ticks,
                 last_played_date = EXCLUDED.last_played_date,
                 is_favorite = EXCLUDED.is_favorite,
                 rating = EXCLUDED.rating,
                 likes = EXCLUDED.likes,
                 audio_stream_index = EXCLUDED.audio_stream_index,
                 subtitle_stream_index = EXCLUDED.subtitle_stream_index,
                 retention_date = NULL",
            user,
            data.key,
            data.played,
            data.play_count,
            data.playback_position_ticks,
            data.last_played_date,
            data.is_favorite,
            data.rating.map(UserRating::value),
            data.likes(),
            data.audio_stream_index,
            data.subtitle_stream_index,
        )
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// `BaseItem.MarkPlayed` with the position reset, for each of `keys`:
    /// played, the position at 0, the play count one up when `date_played`
    /// is given and at least 1, the last played date `date_played`, else
    /// the stored one, else `now`.
    ///
    /// # Errors
    /// The query fails (e.g. the user does not exist).
    pub async fn mark_played(
        &self,
        user: Uuid,
        keys: &[String],
        date_played: Option<DateTime<Utc>>,
        now: DateTime<Utc>,
    ) -> Result<(), Error> {
        sqlx::query!(
            "INSERT INTO user_data (user_id, data_key, played, play_count,
                 playback_position_ticks, last_played_date)
             SELECT DISTINCT $1::uuid, key, true, 1, 0::bigint, COALESCE($3::timestamptz, $4::timestamptz)
             FROM UNNEST($2::text[]) AS key
             ON CONFLICT (user_id, data_key) DO UPDATE SET
                 played = true,
                 play_count = GREATEST(
                     user_data.play_count + CASE WHEN $3 IS NULL THEN 0 ELSE 1 END, 1),
                 playback_position_ticks = 0,
                 last_played_date = COALESCE($3, user_data.last_played_date, $4),
                 retention_date = NULL",
            user,
            keys,
            date_played,
            now,
        )
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// `BaseItem.MarkUnplayed` for each of `keys`: not played, no plays, no
    /// position, no last played date. A key without a row already reads
    /// that way and gets none.
    ///
    /// # Errors
    /// The query fails.
    pub async fn mark_unplayed(&self, user: Uuid, keys: &[String]) -> Result<(), Error> {
        sqlx::query!(
            "UPDATE user_data SET played = false, play_count = 0,
                 playback_position_ticks = 0, last_played_date = NULL, retention_date = NULL
             WHERE user_id = $1 AND data_key = ANY($2)",
            user,
            keys,
        )
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// `CleanupUserDataTask`: deletes the data of every user whose key
    /// no item has used since `before` (the retention date a removal
    /// sets); how many rows.
    ///
    /// # Errors
    /// The query fails.
    pub async fn prune_detached(&self, before: DateTime<Utc>) -> Result<u64, Error> {
        let removed = sqlx::query!(
            "DELETE FROM user_data ud
             WHERE ud.retention_date < $1
               AND NOT EXISTS (SELECT 1 FROM items i WHERE i.user_data_key = ud.data_key)",
            before,
        )
        .execute(self.pool)
        .await?;
        Ok(removed.rows_affected())
    }
}
