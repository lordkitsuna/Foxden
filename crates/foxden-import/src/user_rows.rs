//! Jellyfin's `Users` with their `Permissions`, `Preferences`,
//! `AccessSchedules` and profile `ImageInfos`, as rows of `users`,
//! `user_preferences` and `access_schedules`.

use std::collections::BTreeMap;
use std::path::Path;

use chrono::DateTime;
use chrono::Utc;
use foxden_db::CopyRows;
use foxden_db::CopyValue;
use rusqlite::Row;
use uuid::Uuid;

use crate::file_copy::FileCopy;
use crate::import_error::ImportError;
use crate::jellyfin_source::JellyfinSource;
use crate::source_values;

/// How many `PermissionKind`s there are.
const PERMISSION_COUNT: usize = 24;

/// `PermissionKind`, by stored integer, with its `users` column.
const PERMISSIONS: [&str; PERMISSION_COUNT] = [
    "is_administrator",
    "is_hidden",
    "is_disabled",
    "enable_shared_device_control",
    "enable_remote_access",
    "enable_live_tv_management",
    "enable_live_tv_access",
    "enable_media_playback",
    "enable_audio_playback_transcoding",
    "enable_video_playback_transcoding",
    "enable_content_deletion",
    "enable_content_downloading",
    "enable_sync_transcoding",
    "enable_media_conversion",
    "enable_all_devices",
    "enable_all_channels",
    "enable_all_folders",
    "enable_public_sharing",
    "enable_remote_control_of_other_users",
    "enable_playback_remuxing",
    "force_remote_source_transcoding",
    "enable_collection_management",
    "enable_subtitle_management",
    "enable_lyric_management",
];

/// `PreferenceKind` by stored integer.
const PREFERENCES: &[&str] = &[
    "BlockedTags",
    "BlockedChannels",
    "BlockedMediaFolders",
    "EnabledDevices",
    "EnabledChannels",
    "EnabledFolders",
    "EnableContentDeletionFromFolders",
    "LatestItemExcludes",
    "MyMediaExcludes",
    "GroupedFolders",
    "BlockUnratedItems",
    "OrderedViews",
    "AllowedTags",
];

/// `SubtitlePlaybackMode` by stored integer.
const SUBTITLE_MODES: &[&str] = &["Default", "Always", "OnlyForced", "None", "Smart"];

/// `SyncPlayUserAccessType` by stored integer.
const SYNC_PLAY_ACCESS: &[&str] = &["CreateAndJoinGroups", "JoinGroups", "None"];

/// `DynamicDayOfWeek` by stored integer.
const DAYS: &[&str] = &[
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Everyday",
    "Weekday",
    "Weekend",
];

/// Jellyfin's `Delimiter` between preference values.
const PREFERENCE_DELIMITER: char = ',';

/// The `users` columns filled, in the order of each row's values.
const USER_COLUMNS: &[&str] = &[
    "id",
    "internal_id",
    "username",
    "normalized_username",
    "password_hash",
    "must_update_password",
    "authentication_provider_id",
    "password_reset_provider_id",
    "invalid_login_attempt_count",
    "login_attempts_before_lockout",
    "max_active_sessions",
    "last_activity_date",
    "last_login_date",
    "audio_language_preference",
    "subtitle_language_preference",
    "subtitle_mode",
    "play_default_audio_track",
    "display_missing_episodes",
    "display_collections_view",
    "enable_local_password",
    "hide_played_in_latest",
    "remember_audio_selections",
    "remember_subtitle_selections",
    "enable_next_episode_auto_play",
    "enable_auto_login",
    "enable_user_preference_access",
    "max_parental_rating_score",
    "max_parental_rating_sub_score",
    "remote_client_bitrate_limit",
    "sync_play_access",
    "cast_receiver_id",
    "profile_image_path",
    "profile_image_modified",
    "is_administrator",
    "is_hidden",
    "is_disabled",
    "enable_shared_device_control",
    "enable_remote_access",
    "enable_live_tv_management",
    "enable_live_tv_access",
    "enable_media_playback",
    "enable_audio_playback_transcoding",
    "enable_video_playback_transcoding",
    "enable_content_deletion",
    "enable_content_downloading",
    "enable_sync_transcoding",
    "enable_media_conversion",
    "enable_all_devices",
    "enable_all_channels",
    "enable_all_folders",
    "enable_public_sharing",
    "enable_remote_control_of_other_users",
    "enable_playback_remuxing",
    "force_remote_source_transcoding",
    "enable_collection_management",
    "enable_subtitle_management",
    "enable_lyric_management",
];

/// A `Users` row as stored.
#[expect(clippy::struct_excessive_bools, reason = "one per stored column")]
struct SourceUser {
    id: String,
    internal_id: i64,
    username: String,
    normalized_username: String,
    password: Option<String>,
    must_update_password: bool,
    authentication_provider_id: String,
    password_reset_provider_id: String,
    invalid_login_attempt_count: i64,
    login_attempts_before_lockout: Option<i64>,
    max_active_sessions: i64,
    last_activity_date: Option<String>,
    last_login_date: Option<String>,
    audio_language_preference: Option<String>,
    subtitle_language_preference: Option<String>,
    subtitle_mode: i64,
    play_default_audio_track: bool,
    display_missing_episodes: bool,
    display_collections_view: bool,
    enable_local_password: bool,
    hide_played_in_latest: bool,
    remember_audio_selections: bool,
    remember_subtitle_selections: bool,
    enable_next_episode_auto_play: bool,
    enable_auto_login: bool,
    enable_user_preference_access: bool,
    max_parental_rating_score: Option<i64>,
    max_parental_rating_sub_score: Option<i64>,
    remote_client_bitrate_limit: Option<i64>,
    sync_play_access: i64,
    cast_receiver_id: Option<String>,
}

impl SourceUser {
    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        let username: String = row.get("Username")?;
        // A database Jellyfin never ran `AddNormalizedUsername` on (May
        // 2026) has no such column: filled in as Jellyfin's
        // `UpdateNormalizedUsername` would.
        let normalized_username = match row.get("NormalizedUsername") {
            Ok(normalized) => normalized,
            Err(rusqlite::Error::InvalidColumnName(_)) => {
                foxden_core::normalize_username(&username)
            }
            Err(error) => return Err(error),
        };
        Ok(Self {
            id: row.get("Id")?,
            internal_id: row.get("InternalId")?,
            username,
            normalized_username,
            password: row.get("Password")?,
            must_update_password: row.get("MustUpdatePassword")?,
            authentication_provider_id: row.get("AuthenticationProviderId")?,
            password_reset_provider_id: row.get("PasswordResetProviderId")?,
            invalid_login_attempt_count: row.get("InvalidLoginAttemptCount")?,
            login_attempts_before_lockout: row.get("LoginAttemptsBeforeLockout")?,
            max_active_sessions: row.get("MaxActiveSessions")?,
            last_activity_date: row.get("LastActivityDate")?,
            last_login_date: row.get("LastLoginDate")?,
            audio_language_preference: row.get("AudioLanguagePreference")?,
            subtitle_language_preference: row.get("SubtitleLanguagePreference")?,
            subtitle_mode: row.get("SubtitleMode")?,
            play_default_audio_track: row.get("PlayDefaultAudioTrack")?,
            display_missing_episodes: row.get("DisplayMissingEpisodes")?,
            display_collections_view: row.get("DisplayCollectionsView")?,
            enable_local_password: row.get("EnableLocalPassword")?,
            hide_played_in_latest: row.get("HidePlayedInLatest")?,
            remember_audio_selections: row.get("RememberAudioSelections")?,
            remember_subtitle_selections: row.get("RememberSubtitleSelections")?,
            enable_next_episode_auto_play: row.get("EnableNextEpisodeAutoPlay")?,
            enable_auto_login: row.get("EnableAutoLogin")?,
            enable_user_preference_access: row.get("EnableUserPreferenceAccess")?,
            max_parental_rating_score: row.get("MaxParentalRatingScore")?,
            max_parental_rating_sub_score: row.get("MaxParentalRatingSubScore")?,
            remote_client_bitrate_limit: row.get("RemoteClientBitrateLimit")?,
            sync_play_access: row.get("SyncPlayAccess")?,
            cast_receiver_id: row.get("CastReceiverId")?,
        })
    }
}

/// A user's stored profile image.
struct ProfileImage {
    /// Where it goes here, as stored in `users`.
    path: String,
    modified: DateTime<Utc>,
}

/// The rows of the users tables, and the profile images to copy.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct UserRows {
    pub users: CopyRows,
    pub preferences: CopyRows,
    pub access_schedules: CopyRows,
    pub files: Vec<FileCopy>,
    /// What was skipped (a missing image file).
    pub notes: Vec<String>,
}

impl UserRows {
    /// Reads the users of `source`; profile images go to
    /// `<config_dir>/users/<name>/`, as uploads do here.
    ///
    /// # Errors
    /// A query fails or a value is not as Jellyfin stores it.
    pub(crate) fn read(source: &JellyfinSource, config_dir: &Path) -> Result<Self, ImportError> {
        let connection = source.connection();
        let users = source_values::rows(
            connection,
            "reading users",
            "SELECT * FROM Users ORDER BY InternalId",
            SourceUser::read,
        )?;
        let permissions = read_permissions(source)?;
        let mut rows = Self {
            users: CopyRows::new("users", USER_COLUMNS),
            preferences: CopyRows::new("user_preferences", &["user_id", "kind", "values"]),
            access_schedules: CopyRows::new(
                "access_schedules",
                &["user_id", "day_of_week", "start_hour", "end_hour"],
            ),
            files: Vec::new(),
            notes: Vec::new(),
        };
        let mut images = read_profile_images(source, config_dir, &users, &mut rows)?;
        for user in &users {
            let id = source_values::guid(&user.id)?;
            let image = images.remove(&id);
            let granted = permissions.get(&id).copied().unwrap_or_default();
            push_user(&mut rows.users, user, id, image.as_ref(), &granted)?;
        }
        read_preferences(source, &mut rows.preferences)?;
        read_access_schedules(source, &mut rows.access_schedules)?;
        Ok(rows)
    }
}

fn push_user(
    rows: &mut CopyRows,
    user: &SourceUser,
    id: Uuid,
    image: Option<&ProfileImage>,
    granted: &[bool; PERMISSION_COUNT],
) -> Result<(), ImportError> {
    let subtitle_mode =
        source_values::enum_name("SubtitlePlaybackMode", SUBTITLE_MODES, user.subtitle_mode)?;
    let sync_play_access = source_values::enum_name(
        "SyncPlayUserAccessType",
        SYNC_PLAY_ACCESS,
        user.sync_play_access,
    )?;
    let mut values = vec![
        CopyValue::Uuid(id),
        CopyValue::Integer(user.internal_id),
        CopyValue::Text(&user.username),
        CopyValue::Text(&user.normalized_username),
        CopyValue::text(user.password.as_deref()),
        CopyValue::Bool(user.must_update_password),
        CopyValue::Text(&user.authentication_provider_id),
        CopyValue::Text(&user.password_reset_provider_id),
        CopyValue::Integer(user.invalid_login_attempt_count),
        CopyValue::integer(user.login_attempts_before_lockout),
        CopyValue::Integer(user.max_active_sessions),
        CopyValue::timestamp(source_values::optional_time(
            user.last_activity_date.as_deref(),
        )?),
        CopyValue::timestamp(source_values::optional_time(
            user.last_login_date.as_deref(),
        )?),
        CopyValue::text(user.audio_language_preference.as_deref()),
        CopyValue::text(user.subtitle_language_preference.as_deref()),
        CopyValue::Text(subtitle_mode),
        CopyValue::Bool(user.play_default_audio_track),
        CopyValue::Bool(user.display_missing_episodes),
        CopyValue::Bool(user.display_collections_view),
        CopyValue::Bool(user.enable_local_password),
        CopyValue::Bool(user.hide_played_in_latest),
        CopyValue::Bool(user.remember_audio_selections),
        CopyValue::Bool(user.remember_subtitle_selections),
        CopyValue::Bool(user.enable_next_episode_auto_play),
        CopyValue::Bool(user.enable_auto_login),
        CopyValue::Bool(user.enable_user_preference_access),
        CopyValue::integer(user.max_parental_rating_score),
        CopyValue::integer(user.max_parental_rating_sub_score),
        CopyValue::integer(user.remote_client_bitrate_limit),
        CopyValue::Text(sync_play_access),
        CopyValue::text(user.cast_receiver_id.as_deref()),
        CopyValue::text(image.map(|image| image.path.as_str())),
        CopyValue::timestamp(image.map(|image| image.modified)),
    ];
    for flag in granted {
        values.push(CopyValue::Bool(*flag));
    }
    rows.push(&values);
    Ok(())
}

/// Each user's permissions; a kind without a row is not granted (as
/// `HasPermission`). Rows without a user are leftovers of earlier
/// policy updates.
fn read_permissions(
    source: &JellyfinSource,
) -> Result<BTreeMap<Uuid, [bool; PERMISSION_COUNT]>, ImportError> {
    struct Permission {
        user_id: String,
        kind: i64,
        value: bool,
    }
    let stored = source_values::rows(
        source.connection(),
        "reading permissions",
        "SELECT UserId, Kind, Value FROM Permissions WHERE UserId IS NOT NULL ORDER BY Id",
        |row| {
            Ok(Permission {
                user_id: row.get("UserId")?,
                kind: row.get("Kind")?,
                value: row.get("Value")?,
            })
        },
    )?;
    let mut permissions: BTreeMap<Uuid, [bool; PERMISSION_COUNT]> = BTreeMap::new();
    for permission in stored {
        let column = source_values::enum_name("PermissionKind", &PERMISSIONS, permission.kind)?;
        let index = PERMISSIONS
            .iter()
            .position(|name| *name == column)
            .expect("the name comes from the list");
        let user = source_values::guid(&permission.user_id)?;
        permissions.entry(user).or_default()[index] = permission.value;
    }
    Ok(permissions)
}

/// One user's preference of one kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct PreferenceKey {
    user_id: Uuid,
    kind: &'static str,
}

/// Each user's preferences, the comma-joined values split; the last row
/// of a kind wins.
fn read_preferences(source: &JellyfinSource, rows: &mut CopyRows) -> Result<(), ImportError> {
    struct Preference {
        user_id: String,
        kind: i64,
        value: String,
    }
    let stored = source_values::rows(
        source.connection(),
        "reading preferences",
        "SELECT UserId, Kind, Value FROM Preferences WHERE UserId IS NOT NULL ORDER BY Id",
        |row| {
            Ok(Preference {
                user_id: row.get("UserId")?,
                kind: row.get("Kind")?,
                value: row.get("Value")?,
            })
        },
    )?;
    let mut latest: BTreeMap<PreferenceKey, Vec<String>> = BTreeMap::new();
    for preference in stored {
        let kind = source_values::enum_name("PreferenceKind", PREFERENCES, preference.kind)?;
        let values: Vec<String> = if preference.value.is_empty() {
            Vec::new()
        } else {
            preference
                .value
                .split(PREFERENCE_DELIMITER)
                .map(str::to_owned)
                .collect()
        };
        let key = PreferenceKey {
            user_id: source_values::guid(&preference.user_id)?,
            kind,
        };
        latest.insert(key, values);
    }
    for (key, values) in &latest {
        rows.push(&[
            CopyValue::Uuid(key.user_id),
            CopyValue::Text(key.kind),
            CopyValue::TextArray(values),
        ]);
    }
    Ok(())
}

fn read_access_schedules(source: &JellyfinSource, rows: &mut CopyRows) -> Result<(), ImportError> {
    struct Schedule {
        user_id: String,
        day: i64,
        start: f64,
        end: f64,
    }
    let stored = source_values::rows(
        source.connection(),
        "reading access schedules",
        "SELECT UserId, DayOfWeek, StartHour, EndHour FROM AccessSchedules ORDER BY Id",
        |row| {
            Ok(Schedule {
                user_id: row.get("UserId")?,
                day: row.get("DayOfWeek")?,
                start: row.get("StartHour")?,
                end: row.get("EndHour")?,
            })
        },
    )?;
    for schedule in stored {
        let day = source_values::enum_name("DynamicDayOfWeek", DAYS, schedule.day)?;
        rows.push(&[
            CopyValue::Uuid(source_values::guid(&schedule.user_id)?),
            CopyValue::Text(day),
            CopyValue::Float(schedule.start),
            CopyValue::Float(schedule.end),
        ]);
    }
    Ok(())
}

/// Each user's profile image, copied to where an upload would go here;
/// a missing file is noted and left out.
fn read_profile_images(
    source: &JellyfinSource,
    config_dir: &Path,
    users: &[SourceUser],
    rows: &mut UserRows,
) -> Result<BTreeMap<Uuid, ProfileImage>, ImportError> {
    struct StoredImage {
        user_id: String,
        path: String,
        modified: String,
    }
    let stored = source_values::rows(
        source.connection(),
        "reading profile images",
        "SELECT UserId, Path, LastModified FROM ImageInfos WHERE UserId IS NOT NULL ORDER BY Id",
        |row| {
            Ok(StoredImage {
                user_id: row.get("UserId")?,
                path: row.get("Path")?,
                modified: row.get("LastModified")?,
            })
        },
    )?;
    let mut images = BTreeMap::new();
    for image in stored {
        let user_id = source_values::guid(&image.user_id)?;
        let Some(user) = users
            .iter()
            .find(|user| source_values::guid(&user.id).ok() == Some(user_id))
        else {
            continue;
        };
        let from = source.paths().map(&image.path);
        let Some(file_name) = from.file_name() else {
            continue;
        };
        if !source.folders().holds(&from) {
            rows.notes.push(format!(
                "{}'s profile image {} is outside Jellyfin's folders and is not copied",
                user.username,
                from.display()
            ));
            continue;
        }
        if !from.is_file() {
            rows.notes.push(format!(
                "{}'s profile image {} is missing",
                user.username,
                from.display()
            ));
            continue;
        }
        if !foxden_core::is_folder_name(&user.username) {
            // The server's own rule, so it finds the file where it looks.
            rows.notes.push(format!(
                "{}'s name cannot be a folder name; their profile image goes into the folder {}",
                user.username.escape_debug(),
                user_id.simple()
            ));
        }
        let to = foxden_core::user_folder(&config_dir.join("users"), &user.username, user_id)
            .join(file_name);
        images.insert(
            user_id,
            ProfileImage {
                path: to.to_string_lossy().into_owned(),
                modified: source_values::time(&image.modified)?,
            },
        );
        rows.files.push(FileCopy { from, to });
    }
    Ok(images)
}
