//! `UserDetails`: everything Jellyfin's `GetUserDto` reads about a user.

use std::collections::BTreeMap;

use chrono::DateTime;
use chrono::Utc;
use foxden_core::AccessSchedule;
use foxden_core::PermissionKind;
use uuid::Uuid;

use crate::Error;

/// One access schedule with its row id (`AccessSchedule.Id`).
#[derive(Debug, Clone, PartialEq)]
pub struct StoredAccessSchedule {
    pub id: i64,
    pub schedule: AccessSchedule,
}

/// A user's settings, permissions, schedules and preferences. The default
/// is a user with no name, permissions or preferences (for tests).
#[derive(Debug, Clone, Default, PartialEq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "one field per user setting column"
)]
pub struct UserDetails {
    pub id: Uuid,
    pub username: String,
    pub password_hash: Option<String>,
    pub enable_auto_login: bool,
    pub last_login_date: Option<DateTime<Utc>>,
    pub last_activity_date: Option<DateTime<Utc>>,
    pub profile_image_path: Option<String>,
    /// When the profile image was set (its tag).
    pub profile_image_modified: Option<DateTime<Utc>>,
    pub subtitle_mode: String,
    pub hide_played_in_latest: bool,
    pub enable_local_password: bool,
    pub play_default_audio_track: bool,
    pub display_collections_view: bool,
    pub display_missing_episodes: bool,
    pub audio_language_preference: Option<String>,
    pub remember_audio_selections: bool,
    pub enable_next_episode_auto_play: bool,
    pub remember_subtitle_selections: bool,
    pub subtitle_language_preference: Option<String>,
    pub cast_receiver_id: Option<String>,
    pub max_parental_rating_score: Option<i32>,
    pub max_parental_rating_sub_score: Option<i32>,
    pub enable_user_preference_access: bool,
    pub remote_client_bitrate_limit: Option<i32>,
    pub authentication_provider_id: String,
    pub password_reset_provider_id: String,
    pub invalid_login_attempt_count: i32,
    pub login_attempts_before_lockout: Option<i32>,
    pub max_active_sessions: i32,
    pub sync_play_access: String,
    pub permissions: Vec<PermissionKind>,
    pub access_schedules: Vec<StoredAccessSchedule>,
    /// Preference kind (e.g. `OrderedViews`) → values; missing kinds are empty.
    pub preferences: BTreeMap<String, Vec<String>>,
}

impl UserDetails {
    /// Jellyfin `User.HasPermission`.
    #[must_use]
    pub fn has_permission(&self, kind: PermissionKind) -> bool {
        self.permissions.contains(&kind)
    }

    /// Jellyfin `User.GetPreference`: the values of one kind (empty if unset).
    #[must_use]
    pub fn preference(&self, kind: &str) -> &[String] {
        self.preferences.get(kind).map_or(&[], Vec::as_slice)
    }
}

/// One row of `queries/user_details.sql`.
#[expect(
    clippy::struct_excessive_bools,
    reason = "one field per user setting column"
)]
pub(crate) struct UserDetailsRow {
    pub id: Uuid,
    pub username: String,
    pub password_hash: Option<String>,
    pub enable_auto_login: bool,
    pub last_login_date: Option<DateTime<Utc>>,
    pub last_activity_date: Option<DateTime<Utc>>,
    pub profile_image_path: Option<String>,
    pub profile_image_modified: Option<DateTime<Utc>>,
    pub subtitle_mode: String,
    pub hide_played_in_latest: bool,
    pub enable_local_password: bool,
    pub play_default_audio_track: bool,
    pub display_collections_view: bool,
    pub display_missing_episodes: bool,
    pub audio_language_preference: Option<String>,
    pub remember_audio_selections: bool,
    pub enable_next_episode_auto_play: bool,
    pub remember_subtitle_selections: bool,
    pub subtitle_language_preference: Option<String>,
    pub cast_receiver_id: Option<String>,
    pub max_parental_rating_score: Option<i32>,
    pub max_parental_rating_sub_score: Option<i32>,
    pub enable_user_preference_access: bool,
    pub remote_client_bitrate_limit: Option<i32>,
    pub authentication_provider_id: String,
    pub password_reset_provider_id: String,
    pub invalid_login_attempt_count: i32,
    pub login_attempts_before_lockout: Option<i32>,
    pub max_active_sessions: i32,
    pub sync_play_access: String,
    pub permissions: Vec<String>,
    pub schedule_ids: Vec<i64>,
    pub schedule_days: Vec<String>,
    pub schedule_starts: Vec<f64>,
    pub schedule_ends: Vec<f64>,
    pub preferences: serde_json::Value,
}

impl TryFrom<UserDetailsRow> for UserDetails {
    type Error = Error;

    fn try_from(row: UserDetailsRow) -> Result<Self, Error> {
        let permissions = row
            .permissions
            .iter()
            .map(|name| name.parse::<PermissionKind>())
            .collect::<Result<_, _>>()?;
        let access_schedules = schedules(
            row.schedule_ids,
            &row.schedule_days,
            row.schedule_starts,
            row.schedule_ends,
        )?;
        let preferences = preferences(row.preferences);
        Ok(Self {
            id: row.id,
            username: row.username,
            password_hash: row.password_hash,
            enable_auto_login: row.enable_auto_login,
            last_login_date: row.last_login_date,
            last_activity_date: row.last_activity_date,
            profile_image_path: row.profile_image_path,
            profile_image_modified: row.profile_image_modified,
            subtitle_mode: row.subtitle_mode,
            hide_played_in_latest: row.hide_played_in_latest,
            enable_local_password: row.enable_local_password,
            play_default_audio_track: row.play_default_audio_track,
            display_collections_view: row.display_collections_view,
            display_missing_episodes: row.display_missing_episodes,
            audio_language_preference: row.audio_language_preference,
            remember_audio_selections: row.remember_audio_selections,
            enable_next_episode_auto_play: row.enable_next_episode_auto_play,
            remember_subtitle_selections: row.remember_subtitle_selections,
            subtitle_language_preference: row.subtitle_language_preference,
            cast_receiver_id: row.cast_receiver_id,
            max_parental_rating_score: row.max_parental_rating_score,
            max_parental_rating_sub_score: row.max_parental_rating_sub_score,
            enable_user_preference_access: row.enable_user_preference_access,
            remote_client_bitrate_limit: row.remote_client_bitrate_limit,
            authentication_provider_id: row.authentication_provider_id,
            password_reset_provider_id: row.password_reset_provider_id,
            invalid_login_attempt_count: row.invalid_login_attempt_count,
            login_attempts_before_lockout: row.login_attempts_before_lockout,
            max_active_sessions: row.max_active_sessions,
            sync_play_access: row.sync_play_access,
            permissions,
            access_schedules,
            preferences,
        })
    }
}

/// The schedule columns zipped into schedules.
fn schedules(
    ids: Vec<i64>,
    days: &[String],
    starts: Vec<f64>,
    ends: Vec<f64>,
) -> Result<Vec<StoredAccessSchedule>, Error> {
    let mut schedules = Vec::with_capacity(ids.len());
    for (((id, day), start_hour), end_hour) in ids.into_iter().zip(days).zip(starts).zip(ends) {
        schedules.push(StoredAccessSchedule {
            id,
            schedule: AccessSchedule {
                day_of_week: day.parse()?,
                start_hour,
                end_hour,
            },
        });
    }
    Ok(schedules)
}

/// The `{kind: [values]}` JSON object as a map.
fn preferences(value: serde_json::Value) -> BTreeMap<String, Vec<String>> {
    let serde_json::Value::Object(map) = value else {
        return BTreeMap::new();
    };
    map.into_iter()
        .map(|(kind, values)| {
            let values = values
                .as_array()
                .map(|values| {
                    values
                        .iter()
                        .filter_map(|value| value.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            (kind, values)
        })
        .collect()
}
