//! `EqualizerProfileRepository`: the `equalizer_profiles` table (P23.8p),
//! each user's named parametric equalizer settings.

use foxden_core::EqualizerFilter;
use foxden_core::EqualizerSettings;
use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

use crate::Error;

/// A stored profile.
#[derive(Debug, Clone, PartialEq)]
pub struct EqualizerProfile {
    pub id: Uuid,
    pub name: String,
    pub settings: EqualizerSettings,
}

/// Reads and writes the profiles.
#[derive(Debug, Clone, Copy)]
pub struct EqualizerProfileRepository<'pool> {
    pool: &'pool PgPool,
}

impl<'pool> EqualizerProfileRepository<'pool> {
    /// A repository using `pool`.
    #[must_use]
    pub const fn new(pool: &'pool PgPool) -> Self {
        Self { pool }
    }

    /// `user`'s profiles, by name.
    ///
    /// # Errors
    /// The query fails or a stored profile is not readable.
    pub async fn of_user(&self, user: Uuid) -> Result<Vec<EqualizerProfile>, Error> {
        let rows = sqlx::query!(
            "SELECT id, name, preamp, filters FROM equalizer_profiles
             WHERE user_id = $1 ORDER BY lower(name), created_at",
            user,
        )
        .fetch_all(self.pool)
        .await?;
        let mut profiles = Vec::new();
        for row in rows {
            let filters: Vec<EqualizerFilter> = serde_json::from_value(row.filters)?;
            profiles.push(EqualizerProfile {
                id: row.id,
                name: row.name,
                settings: EqualizerSettings {
                    preamp: row.preamp,
                    filters,
                },
            });
        }
        Ok(profiles)
    }

    /// Stores a new profile of `user`.
    ///
    /// # Errors
    /// The query fails.
    pub async fn insert(&self, user: Uuid, profile: &EqualizerProfile) -> Result<(), Error> {
        let filters: Value = serde_json::to_value(&profile.settings.filters)?;
        sqlx::query!(
            "INSERT INTO equalizer_profiles (id, user_id, name, preamp, filters)
             VALUES ($1, $2, $3, $4, $5)",
            profile.id,
            user,
            profile.name,
            profile.settings.preamp,
            filters,
        )
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// Replaces `user`'s profile `profile.id`; false when they have none
    /// by that id.
    ///
    /// # Errors
    /// The query fails.
    pub async fn update(&self, user: Uuid, profile: &EqualizerProfile) -> Result<bool, Error> {
        let filters: Value = serde_json::to_value(&profile.settings.filters)?;
        let done = sqlx::query!(
            "UPDATE equalizer_profiles SET name = $3, preamp = $4, filters = $5
             WHERE id = $1 AND user_id = $2",
            profile.id,
            user,
            profile.name,
            profile.settings.preamp,
            filters,
        )
        .execute(self.pool)
        .await?;
        Ok(done.rows_affected() > 0)
    }

    /// Deletes `user`'s profile `id`; false when they have none by it.
    ///
    /// # Errors
    /// The query fails.
    pub async fn delete(&self, user: Uuid, id: Uuid) -> Result<bool, Error> {
        let done = sqlx::query!(
            "DELETE FROM equalizer_profiles WHERE id = $1 AND user_id = $2",
            id,
            user,
        )
        .execute(self.pool)
        .await?;
        Ok(done.rows_affected() > 0)
    }
}
