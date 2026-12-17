//! `LibraryTrackDefaultsRepository`: the `library_track_defaults` table
//! (P23.8n), each user's audio and subtitle defaults per library.

use foxden_core::ItemId;
use sqlx::PgPool;
use uuid::Uuid;

use crate::Error;

/// A user's defaults for one library; `None` follows the user's settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryTrackDefaults {
    pub library_id: ItemId,
    pub audio_language: Option<String>,
    pub subtitle_language: Option<String>,
    /// A `SubtitlePlaybackMode` name.
    pub subtitle_mode: Option<String>,
}

impl LibraryTrackDefaults {
    /// Whether none is set (the library follows the user's settings).
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.audio_language.is_none()
            && self.subtitle_language.is_none()
            && self.subtitle_mode.is_none()
    }
}

/// Reads and writes the defaults.
#[derive(Debug, Clone, Copy)]
pub struct LibraryTrackDefaultsRepository<'pool> {
    pool: &'pool PgPool,
}

impl<'pool> LibraryTrackDefaultsRepository<'pool> {
    /// A repository using `pool`.
    #[must_use]
    pub const fn new(pool: &'pool PgPool) -> Self {
        Self { pool }
    }

    /// `user`'s defaults, by library.
    ///
    /// # Errors
    /// The query fails.
    pub async fn of_user(&self, user: Uuid) -> Result<Vec<LibraryTrackDefaults>, Error> {
        let rows = sqlx::query!(
            "SELECT library_id, audio_language, subtitle_language, subtitle_mode
             FROM library_track_defaults WHERE user_id = $1 ORDER BY library_id",
            user,
        )
        .fetch_all(self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| LibraryTrackDefaults {
                library_id: ItemId::from_uuid(row.library_id),
                audio_language: row.audio_language,
                subtitle_language: row.subtitle_language,
                subtitle_mode: row.subtitle_mode,
            })
            .collect())
    }

    /// Sets `user`'s defaults for `defaults.library_id`; with none set,
    /// the library follows the user's settings again.
    ///
    /// # Errors
    /// The query fails (an unknown user or library among them).
    pub async fn set(&self, user: Uuid, defaults: &LibraryTrackDefaults) -> Result<(), Error> {
        if defaults.is_empty() {
            sqlx::query!(
                "DELETE FROM library_track_defaults WHERE user_id = $1 AND library_id = $2",
                user,
                defaults.library_id.as_uuid(),
            )
            .execute(self.pool)
            .await?;
            return Ok(());
        }
        sqlx::query!(
            "INSERT INTO library_track_defaults
                 (user_id, library_id, audio_language, subtitle_language, subtitle_mode)
             VALUES ($1, $2, $3, $4, $5)
             ON CONFLICT (user_id, library_id) DO UPDATE SET
                 audio_language = EXCLUDED.audio_language,
                 subtitle_language = EXCLUDED.subtitle_language,
                 subtitle_mode = EXCLUDED.subtitle_mode",
            user,
            defaults.library_id.as_uuid(),
            defaults.audio_language,
            defaults.subtitle_language,
            defaults.subtitle_mode,
        )
        .execute(self.pool)
        .await?;
        Ok(())
    }
}
