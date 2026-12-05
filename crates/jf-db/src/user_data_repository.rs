//! `UserDataRepository`: the `user_data` table, one row per user and user
//! data key (Jellyfin's `UserData` with its `CustomDataKey`).

use chrono::DateTime;
use chrono::Utc;
use jf_core::UserItemData;
use jf_core::UserRating;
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
}
