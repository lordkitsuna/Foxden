//! A `UserPolicy` body as `UpdatePolicyAsync` stores it.

use axum::http::StatusCode;
use foxden_core::AccessSchedule;
use foxden_core::DynamicDayOfWeek;
use foxden_core::PermissionKind;
use foxden_db::PolicyUpdate;
use foxden_db::PreferenceValues;
use foxden_model::JfGuid;
use foxden_model::generated::objects::UserPolicy;

use crate::ApiError;

/// `UpdatePolicyAsync`'s values: `LoginAttemptsBeforeLockout` -1 → none and
/// 0 → 3; every permission flag; the schedules replace the stored ones (their
/// `Id`/`UserId` are ignored; hours outside 0–24 are refused with 400, where
/// Jellyfin's SQLite stored them); the preferences it sets (missing lists
/// are stored empty, where Jellyfin fails with 400 on a null).
///
/// # Errors
/// A schedule's hours are outside 0–24.
pub fn policy_update(policy: &UserPolicy) -> Result<PolicyUpdate<'_>, ApiError> {
    let login_attempts_before_lockout = match policy.login_attempts_before_lockout {
        -1 => None,
        0 => Some(3),
        attempts => Some(attempts),
    };
    Ok(PolicyUpdate {
        max_parental_rating_score: policy.max_parental_rating,
        max_parental_rating_sub_score: policy.max_parental_sub_rating,
        enable_user_preference_access: policy.enable_user_preference_access,
        remote_client_bitrate_limit: policy.remote_client_bitrate_limit,
        authentication_provider_id: &policy.authentication_provider_id,
        password_reset_provider_id: &policy.password_reset_provider_id,
        invalid_login_attempt_count: policy.invalid_login_attempt_count,
        login_attempts_before_lockout,
        max_active_sessions: policy.max_active_sessions,
        sync_play_access: policy.sync_play_access.as_str(),
        permissions: granted_permissions(policy),
        access_schedules: schedules(policy)?,
        preferences: preferences(policy),
    })
}

/// `UserPolicy`'s `[Required(AllowEmptyStrings = false)]` provider ids:
/// missing, empty or white space fails model validation (400) before the
/// action runs, as in Jellyfin. Stored empty, `AuthenticationProviderId`
/// would mean the local password, which a sign-in provider's user does
/// not have: a policy without it would make them sign in with none.
///
/// # Errors
/// A provider id is blank.
pub fn check_required(policy: &UserPolicy) -> Result<(), ApiError> {
    let mut errors = Vec::new();
    let required = [
        (
            "AuthenticationProviderId",
            &policy.authentication_provider_id,
        ),
        (
            "PasswordResetProviderId",
            &policy.password_reset_provider_id,
        ),
    ];
    for (name, value) in required {
        if value.trim().is_empty() {
            errors.push((
                name.to_owned(),
                vec![format!("The {name} field is required.")],
            ));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(ApiError::Validation(errors))
    }
}

fn granted_permissions(policy: &UserPolicy) -> Vec<PermissionKind> {
    use PermissionKind as Kind;
    let flags = [
        (Kind::IsAdministrator, policy.is_administrator),
        (Kind::IsHidden, policy.is_hidden),
        (Kind::IsDisabled, policy.is_disabled),
        (
            Kind::EnableSharedDeviceControl,
            policy.enable_shared_device_control,
        ),
        (Kind::EnableRemoteAccess, policy.enable_remote_access),
        (
            Kind::EnableLiveTvManagement,
            policy.enable_live_tv_management,
        ),
        (Kind::EnableLiveTvAccess, policy.enable_live_tv_access),
        (Kind::EnableMediaPlayback, policy.enable_media_playback),
        (
            Kind::EnableAudioPlaybackTranscoding,
            policy.enable_audio_playback_transcoding,
        ),
        (
            Kind::EnableVideoPlaybackTranscoding,
            policy.enable_video_playback_transcoding,
        ),
        (Kind::EnableContentDeletion, policy.enable_content_deletion),
        (
            Kind::EnableContentDownloading,
            policy.enable_content_downloading,
        ),
        (Kind::EnableSyncTranscoding, policy.enable_sync_transcoding),
        (Kind::EnableMediaConversion, policy.enable_media_conversion),
        (Kind::EnableAllChannels, policy.enable_all_channels),
        (Kind::EnableAllDevices, policy.enable_all_devices),
        (Kind::EnableAllFolders, policy.enable_all_folders),
        (
            Kind::EnableRemoteControlOfOtherUsers,
            policy.enable_remote_control_of_other_users,
        ),
        (
            Kind::EnablePlaybackRemuxing,
            policy.enable_playback_remuxing,
        ),
        (
            Kind::EnableCollectionManagement,
            policy.enable_collection_management,
        ),
        (
            Kind::EnableSubtitleManagement,
            policy.enable_subtitle_management,
        ),
        (Kind::EnableLyricManagement, policy.enable_lyric_management),
        (
            Kind::ForceRemoteSourceTranscoding,
            policy.force_remote_source_transcoding,
        ),
        (Kind::EnablePublicSharing, policy.enable_public_sharing),
    ];
    let mut granted = Vec::new();
    for (kind, set) in flags {
        if set {
            granted.push(kind);
        }
    }
    granted
}

fn schedules(policy: &UserPolicy) -> Result<Vec<AccessSchedule>, ApiError> {
    let mut schedules = Vec::new();
    for schedule in policy.access_schedules.iter().flatten() {
        let in_range = |hour: f64| (0.0..=24.0).contains(&hour);
        if !in_range(schedule.start_hour) || !in_range(schedule.end_hour) {
            return Err(ApiError::Exception(StatusCode::BAD_REQUEST));
        }
        let day_of_week: DynamicDayOfWeek = schedule
            .day_of_week
            .as_str()
            .parse()
            .map_err(|_| ApiError::Exception(StatusCode::BAD_REQUEST))?;
        schedules.push(AccessSchedule {
            day_of_week,
            start_hour: schedule.start_hour,
            end_hour: schedule.end_hour,
        });
    }
    Ok(schedules)
}

/// The preferences `UpdatePolicyAsync` sets, GUIDs as .NET writes them
/// (`ToString()`: "D").
fn preferences(policy: &UserPolicy) -> Vec<PreferenceValues> {
    let strings = |values: &Option<Vec<String>>| values.clone().unwrap_or_default();
    let guids = |values: &Option<Vec<JfGuid>>| -> Vec<String> {
        values
            .iter()
            .flatten()
            .map(|value| value.into_uuid().hyphenated().to_string())
            .collect()
    };
    let unrated: Vec<String> = policy
        .block_unrated_items
        .iter()
        .flatten()
        .map(|item| item.as_str().to_owned())
        .collect();
    vec![
        PreferenceValues {
            kind: "BlockUnratedItems",
            values: unrated,
        },
        PreferenceValues {
            kind: "BlockedTags",
            values: strings(&policy.blocked_tags),
        },
        PreferenceValues {
            kind: "AllowedTags",
            values: strings(&policy.allowed_tags),
        },
        PreferenceValues {
            kind: "EnabledChannels",
            values: guids(&policy.enabled_channels),
        },
        PreferenceValues {
            kind: "EnabledDevices",
            values: strings(&policy.enabled_devices),
        },
        PreferenceValues {
            kind: "EnabledFolders",
            values: guids(&policy.enabled_folders),
        },
        PreferenceValues {
            kind: "EnableContentDeletionFromFolders",
            values: strings(&policy.enable_content_deletion_from_folders),
        },
    ]
}
