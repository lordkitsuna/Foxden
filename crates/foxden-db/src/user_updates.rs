//! Creating, deleting and updating users (Jellyfin `UserManager`).

use foxden_core::AccessSchedule;
use foxden_core::PermissionKind;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::Error;
use crate::NewUser;
use crate::UserRepository;

/// How many users there are, are administrators and are enabled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UserCounts {
    pub total: i64,
    pub administrators: i64,
    pub enabled: i64,
}

/// What `UserRepository::delete` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UserDeletion {
    /// Deleted, with the devices that were logged in.
    Deleted {
        device_ids: Vec<String>,
    },
    Missing,
    /// Refused: the server keeps at least one user.
    LastUser,
    /// Refused: the server keeps at least one administrator.
    LastAdministrator,
}

/// What `UserRepository::update_policy` did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolicyChange {
    Updated,
    Missing,
    /// Refused: it would leave no administrator.
    LastAdministrator,
    /// Refused: it would leave no enabled user.
    LastEnabled,
}

/// One preference kind's new values (Jellyfin `SetPreference`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreferenceValues {
    /// The `PreferenceKind` name, e.g. `EnabledDevices`.
    pub kind: &'static str,
    pub values: Vec<String>,
}

/// `UpdateConfigurationAsync`'s values.
#[derive(Debug, Clone)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "one field per UserConfiguration flag"
)]
pub struct ConfigurationUpdate<'a> {
    pub subtitle_mode: &'a str,
    pub hide_played_in_latest: bool,
    pub enable_local_password: bool,
    pub play_default_audio_track: bool,
    pub display_collections_view: bool,
    pub display_missing_episodes: bool,
    pub audio_language_preference: Option<&'a str>,
    pub remember_audio_selections: bool,
    pub enable_next_episode_auto_play: bool,
    pub remember_subtitle_selections: bool,
    pub subtitle_language_preference: Option<&'a str>,
    /// Set only when `Some` (Jellyfin keeps the old value otherwise).
    pub cast_receiver_id: Option<&'a str>,
    /// Replace the stored values of these kinds.
    pub preferences: Vec<PreferenceValues>,
}

/// `UpdatePolicyAsync`'s values.
#[derive(Debug, Clone)]
pub struct PolicyUpdate<'a> {
    pub max_parental_rating_score: Option<i32>,
    pub max_parental_rating_sub_score: Option<i32>,
    pub enable_user_preference_access: bool,
    pub remote_client_bitrate_limit: i32,
    pub authentication_provider_id: &'a str,
    pub password_reset_provider_id: &'a str,
    pub invalid_login_attempt_count: i32,
    pub login_attempts_before_lockout: Option<i32>,
    pub max_active_sessions: i32,
    pub sync_play_access: &'a str,
    /// The granted permissions; every other one is revoked.
    pub permissions: Vec<PermissionKind>,
    /// Replaces the stored schedules.
    pub access_schedules: Vec<AccessSchedule>,
    /// Replace the stored values of these kinds.
    pub preferences: Vec<PreferenceValues>,
}

impl UserRepository<'_> {
    /// Creates a user with Jellyfin's default permissions (the column
    /// defaults). Returns false when the name is taken.
    ///
    /// # Errors
    /// The query fails.
    pub async fn create(&self, user: &NewUser<'_>) -> Result<bool, Error> {
        let result = sqlx::query!(
            "INSERT INTO users (id, username, normalized_username, authentication_provider_id,
                                password_reset_provider_id, is_administrator,
                                enable_content_deletion, enable_remote_control_of_other_users)
             VALUES ($1, $2, $3, $4, $5, $6, $6, $6)
             ON CONFLICT DO NOTHING",
            user.id,
            user.username,
            user.normalized_username,
            user.authentication_provider_id,
            user.password_reset_provider_id,
            user.administrator,
        )
        .execute(self.pool)
        .await?;
        Ok(result.rows_affected() > 0)
    }

    /// Deletes a user with its devices, preferences, schedules and the
    /// libraries it owns, their items included (left behind, they would
    /// show to everyone), unless it is the last user or the last
    /// administrator (checked with the users locked).
    ///
    /// # Errors
    /// The query fails.
    pub async fn delete(&self, id: Uuid) -> Result<UserDeletion, Error> {
        let mut transaction = self.pool.begin().await?;
        let counts = locked_counts(&mut transaction).await?;
        let Some(is_administrator) =
            sqlx::query_scalar!("SELECT is_administrator FROM users WHERE id = $1", id)
                .fetch_optional(&mut *transaction)
                .await?
        else {
            return Ok(UserDeletion::Missing);
        };
        if counts.total == 1 {
            return Ok(UserDeletion::LastUser);
        }
        if is_administrator && counts.administrators == 1 {
            return Ok(UserDeletion::LastAdministrator);
        }
        let device_ids = sqlx::query_scalar!(
            "DELETE FROM devices WHERE user_id = $1 RETURNING device_id",
            id
        )
        .fetch_all(&mut *transaction)
        .await?;
        sqlx::query!(
            "WITH owned_items AS (
                 DELETE FROM items WHERE id IN (SELECT id FROM libraries WHERE owner_id = $1)
             )
             DELETE FROM users WHERE id = $1",
            id,
        )
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(UserDeletion::Deleted { device_ids })
    }

    /// The user counts, in one snapshot.
    ///
    /// # Errors
    /// The query fails.
    pub async fn counts(&self) -> Result<UserCounts, Error> {
        let counts = sqlx::query_as!(
            UserCounts,
            r#"SELECT count(*) AS "total!",
                      count(*) FILTER (WHERE is_administrator) AS "administrators!",
                      count(*) FILTER (WHERE NOT is_disabled) AS "enabled!"
               FROM users"#
        )
        .fetch_one(self.pool)
        .await?;
        Ok(counts)
    }

    /// Stores a user's configuration. Returns whether the user exists.
    ///
    /// # Errors
    /// The query fails.
    pub async fn update_configuration(
        &self,
        id: Uuid,
        update: &ConfigurationUpdate<'_>,
    ) -> Result<bool, Error> {
        let mut transaction = self.pool.begin().await?;
        let result = sqlx::query!(
            "UPDATE users SET subtitle_mode = $2, hide_played_in_latest = $3,
                              enable_local_password = $4, play_default_audio_track = $5,
                              display_collections_view = $6, display_missing_episodes = $7,
                              audio_language_preference = $8, remember_audio_selections = $9,
                              enable_next_episode_auto_play = $10,
                              remember_subtitle_selections = $11,
                              subtitle_language_preference = $12,
                              cast_receiver_id = COALESCE($13, cast_receiver_id)
             WHERE id = $1",
            id,
            update.subtitle_mode,
            update.hide_played_in_latest,
            update.enable_local_password,
            update.play_default_audio_track,
            update.display_collections_view,
            update.display_missing_episodes,
            update.audio_language_preference,
            update.remember_audio_selections,
            update.enable_next_episode_auto_play,
            update.remember_subtitle_selections,
            update.subtitle_language_preference,
            update.cast_receiver_id,
        )
        .execute(&mut *transaction)
        .await?;
        if result.rows_affected() == 0 {
            return Ok(false);
        }
        set_preferences(&mut transaction, id, &update.preferences).await?;
        transaction.commit().await?;
        Ok(true)
    }

    /// Stores a user's policy, unless it leaves no administrator or no
    /// enabled user (checked with the users locked).
    ///
    /// # Errors
    /// The query fails.
    pub async fn update_policy(
        &self,
        id: Uuid,
        update: &PolicyUpdate<'_>,
    ) -> Result<PolicyChange, Error> {
        let mut transaction = self.pool.begin().await?;
        let counts = locked_counts(&mut transaction).await?;
        let Some(current) = sqlx::query!(
            "SELECT is_administrator, is_disabled FROM users WHERE id = $1",
            id
        )
        .fetch_optional(&mut *transaction)
        .await?
        else {
            return Ok(PolicyChange::Missing);
        };
        let grants = |kind| update.permissions.contains(&kind);
        if current.is_administrator
            && !grants(PermissionKind::IsAdministrator)
            && counts.administrators == 1
        {
            return Ok(PolicyChange::LastAdministrator);
        }
        if !current.is_disabled && grants(PermissionKind::IsDisabled) && counts.enabled == 1 {
            return Ok(PolicyChange::LastEnabled);
        }
        update_policy_columns(&mut transaction, id, update).await?;
        update_permissions(&mut transaction, id, &update.permissions).await?;
        sqlx::query!("DELETE FROM access_schedules WHERE user_id = $1", id)
            .execute(&mut *transaction)
            .await?;
        let days: Vec<&str> = update
            .access_schedules
            .iter()
            .map(|schedule| schedule.day_of_week.as_str())
            .collect();
        let starts: Vec<f64> = update
            .access_schedules
            .iter()
            .map(|s| s.start_hour)
            .collect();
        let ends: Vec<f64> = update.access_schedules.iter().map(|s| s.end_hour).collect();
        sqlx::query!(
            "INSERT INTO access_schedules (user_id, day_of_week, start_hour, end_hour)
             SELECT $1, day, start_hour, end_hour
             FROM unnest($2::text[], $3::float8[], $4::float8[]) AS s (day, start_hour, end_hour)",
            id,
            &days as &[&str],
            &starts,
            &ends,
        )
        .execute(&mut *transaction)
        .await?;
        set_preferences(&mut transaction, id, &update.preferences).await?;
        transaction.commit().await?;
        Ok(PolicyChange::Updated)
    }
}

/// The user counts, with every user locked until the transaction ends:
/// two administrators removing each other cannot both see the other one.
async fn locked_counts(connection: &mut PgConnection) -> Result<UserCounts, Error> {
    sqlx::query_scalar!("SELECT id FROM users FOR UPDATE")
        .fetch_all(&mut *connection)
        .await?;
    let counts = sqlx::query_as!(
        UserCounts,
        r#"SELECT count(*) AS "total!",
                  count(*) FILTER (WHERE is_administrator) AS "administrators!",
                  count(*) FILTER (WHERE NOT is_disabled) AS "enabled!"
           FROM users"#
    )
    .fetch_one(&mut *connection)
    .await?;
    Ok(counts)
}

async fn update_policy_columns(
    connection: &mut PgConnection,
    id: Uuid,
    update: &PolicyUpdate<'_>,
) -> Result<bool, Error> {
    let result = sqlx::query!(
        "UPDATE users SET max_parental_rating_score = $2, max_parental_rating_sub_score = $3,
                          enable_user_preference_access = $4, remote_client_bitrate_limit = $5,
                          authentication_provider_id = $6, password_reset_provider_id = $7,
                          invalid_login_attempt_count = $8, login_attempts_before_lockout = $9,
                          max_active_sessions = $10, sync_play_access = $11
         WHERE id = $1",
        id,
        update.max_parental_rating_score,
        update.max_parental_rating_sub_score,
        update.enable_user_preference_access,
        update.remote_client_bitrate_limit,
        update.authentication_provider_id,
        update.password_reset_provider_id,
        update.invalid_login_attempt_count,
        update.login_attempts_before_lockout,
        update.max_active_sessions,
        update.sync_play_access,
    )
    .execute(&mut *connection)
    .await?;
    Ok(result.rows_affected() > 0)
}

async fn update_permissions(
    connection: &mut PgConnection,
    id: Uuid,
    granted: &[PermissionKind],
) -> Result<(), Error> {
    use PermissionKind as Kind;
    let has = |kind| granted.contains(&kind);
    sqlx::query!(
        "UPDATE users SET is_administrator = $2, is_hidden = $3, is_disabled = $4,
                          enable_shared_device_control = $5, enable_remote_access = $6,
                          enable_live_tv_management = $7, enable_live_tv_access = $8,
                          enable_media_playback = $9, enable_audio_playback_transcoding = $10,
                          enable_video_playback_transcoding = $11, enable_content_deletion = $12,
                          enable_content_downloading = $13, enable_sync_transcoding = $14,
                          enable_media_conversion = $15, enable_all_devices = $16,
                          enable_all_channels = $17, enable_all_folders = $18,
                          enable_public_sharing = $19, enable_remote_control_of_other_users = $20,
                          enable_playback_remuxing = $21, force_remote_source_transcoding = $22,
                          enable_collection_management = $23, enable_subtitle_management = $24,
                          enable_lyric_management = $25
         WHERE id = $1",
        id,
        has(Kind::IsAdministrator),
        has(Kind::IsHidden),
        has(Kind::IsDisabled),
        has(Kind::EnableSharedDeviceControl),
        has(Kind::EnableRemoteAccess),
        has(Kind::EnableLiveTvManagement),
        has(Kind::EnableLiveTvAccess),
        has(Kind::EnableMediaPlayback),
        has(Kind::EnableAudioPlaybackTranscoding),
        has(Kind::EnableVideoPlaybackTranscoding),
        has(Kind::EnableContentDeletion),
        has(Kind::EnableContentDownloading),
        has(Kind::EnableSyncTranscoding),
        has(Kind::EnableMediaConversion),
        has(Kind::EnableAllDevices),
        has(Kind::EnableAllChannels),
        has(Kind::EnableAllFolders),
        has(Kind::EnablePublicSharing),
        has(Kind::EnableRemoteControlOfOtherUsers),
        has(Kind::EnablePlaybackRemuxing),
        has(Kind::ForceRemoteSourceTranscoding),
        has(Kind::EnableCollectionManagement),
        has(Kind::EnableSubtitleManagement),
        has(Kind::EnableLyricManagement),
    )
    .execute(&mut *connection)
    .await?;
    Ok(())
}

/// Jellyfin `SetPreference`: replaces each kind's values.
async fn set_preferences(
    connection: &mut PgConnection,
    id: Uuid,
    preferences: &[PreferenceValues],
) -> Result<(), Error> {
    for preference in preferences {
        sqlx::query!(
            "INSERT INTO user_preferences (user_id, kind, values) VALUES ($1, $2, $3)
             ON CONFLICT (user_id, kind) DO UPDATE SET values = EXCLUDED.values",
            id,
            preference.kind,
            &preference.values,
        )
        .execute(&mut *connection)
        .await?;
    }
    Ok(())
}
