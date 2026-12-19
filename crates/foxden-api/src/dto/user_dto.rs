//! `UserDto` as Jellyfin's `UserManager.GetUserDto` builds it.

use foxden_core::PermissionKind;
use foxden_db::UserDetails;
use foxden_model::JfGuid;
use foxden_model::generated::enums::DynamicDayOfWeek;
use foxden_model::generated::enums::SubtitlePlaybackMode;
use foxden_model::generated::enums::SyncPlayUserAccessType;
use foxden_model::generated::enums::UnratedItem;
use foxden_model::generated::objects::AccessSchedule;
use foxden_model::generated::objects::ServerConfiguration;
use foxden_model::generated::objects::UserConfiguration;
use foxden_model::generated::objects::UserDto;
use foxden_model::generated::objects::UserPolicy;

/// `GetUserDto(user)`. `HasPassword` is the default provider's (a stored
/// hash), or true for a user of another provider.
#[must_use]
pub fn user_dto(user: &UserDetails, server: &ServerConfiguration, server_id: &str) -> UserDto {
    // A sign-in provider's user always has one (Jellyfin's
    // `InvalidAuthProvider` and the LDAP plugin answer true).
    let has_password = !foxden_auth::uses_local_password(&user.authentication_provider_id)
        || user
            .password_hash
            .as_deref()
            .is_some_and(|hash| !hash.is_empty());
    UserDto {
        configuration: Some(user_configuration(user, server)),
        enable_auto_login: Some(user.enable_auto_login),
        has_configured_easy_password: false,
        has_configured_password: has_password,
        has_password,
        id: JfGuid::from(user.id),
        last_activity_date: user.last_activity_date.map(Into::into),
        last_login_date: user.last_login_date.map(Into::into),
        name: Some(user.username.clone()),
        policy: Some(user_policy(user)),
        primary_image_aspect_ratio: None,
        primary_image_tag: profile_image_tag(user),
        server_id: Some(server_id.to_owned()),
        server_name: None,
    }
}

/// `GetImageCacheTag(user)`: the MD5 of the profile image's path and
/// date in ticks.
#[must_use]
pub fn profile_image_tag(user: &UserDetails) -> Option<String> {
    let path = user.profile_image_path.as_deref()?;
    let ticks = user
        .profile_image_modified
        .map_or(0, foxden_core::dotnet_date::ticks);
    Some(
        foxden_core::md5_guid(&format!("{path}{ticks}"))
            .simple()
            .to_string(),
    )
}

/// Values of a preference read as GUIDs (`GetPreferenceValues<Guid>`);
/// unreadable ones are left out.
fn guids(user: &UserDetails, kind: &str) -> Vec<JfGuid> {
    user.preference(kind)
        .iter()
        .filter_map(|value| value.parse().ok())
        .collect()
}

fn strings(user: &UserDetails, kind: &str) -> Vec<String> {
    user.preference(kind).to_vec()
}

/// The configuration part. `CastReceiverId`: the user's choice when the
/// server lists it, else the server's first application (or none).
fn user_configuration(user: &UserDetails, server: &ServerConfiguration) -> UserConfiguration {
    let applications = &server.cast_receiver_applications;
    let first = applications
        .first()
        .map(|application| application.id.clone());
    let cast_receiver_id = match user.cast_receiver_id.as_deref().filter(|id| !id.is_empty()) {
        None => first,
        Some(chosen) => applications
            .iter()
            .find(|application| application.id == chosen)
            .map(|application| application.id.clone())
            .or(first),
    };
    UserConfiguration {
        audio_language_preference: user.audio_language_preference.clone(),
        cast_receiver_id,
        display_collections_view: user.display_collections_view,
        display_missing_episodes: user.display_missing_episodes,
        enable_local_password: user.enable_local_password,
        enable_next_episode_auto_play: user.enable_next_episode_auto_play,
        grouped_folders: guids(user, "GroupedFolders"),
        hide_played_in_latest: user.hide_played_in_latest,
        latest_items_excludes: guids(user, "LatestItemExcludes"),
        my_media_excludes: guids(user, "MyMediaExcludes"),
        ordered_views: guids(user, "OrderedViews"),
        play_default_audio_track: user.play_default_audio_track,
        remember_audio_selections: user.remember_audio_selections,
        remember_subtitle_selections: user.remember_subtitle_selections,
        subtitle_language_preference: Some(
            user.subtitle_language_preference
                .clone()
                .unwrap_or_default(),
        ),
        subtitle_mode: user
            .subtitle_mode
            .parse()
            .unwrap_or(SubtitlePlaybackMode::Default),
    }
}

/// The policy part. `EnableLyricManagement` keeps `UserPolicy`'s default
/// (false): Jellyfin's `GetUserDto` never copies it.
fn user_policy(user: &UserDetails) -> UserPolicy {
    use PermissionKind as Kind;
    let has = |kind| user.has_permission(kind);
    UserPolicy {
        access_schedules: Some(access_schedules(user)),
        allowed_tags: Some(strings(user, "AllowedTags")),
        authentication_provider_id: user.authentication_provider_id.clone(),
        block_unrated_items: Some(
            user.preference("BlockUnratedItems")
                .iter()
                .filter_map(|value| value.parse::<UnratedItem>().ok())
                .collect(),
        ),
        blocked_channels: Some(guids(user, "BlockedChannels")),
        blocked_media_folders: Some(guids(user, "BlockedMediaFolders")),
        blocked_tags: Some(strings(user, "BlockedTags")),
        enable_all_channels: has(Kind::EnableAllChannels),
        enable_all_devices: has(Kind::EnableAllDevices),
        enable_all_folders: has(Kind::EnableAllFolders),
        enable_audio_playback_transcoding: has(Kind::EnableAudioPlaybackTranscoding),
        enable_collection_management: has(Kind::EnableCollectionManagement),
        enable_content_deletion: has(Kind::EnableContentDeletion),
        enable_content_deletion_from_folders: Some(strings(
            user,
            "EnableContentDeletionFromFolders",
        )),
        enable_content_downloading: has(Kind::EnableContentDownloading),
        enable_live_tv_access: has(Kind::EnableLiveTvAccess),
        enable_live_tv_management: has(Kind::EnableLiveTvManagement),
        enable_lyric_management: false,
        enable_media_conversion: has(Kind::EnableMediaConversion),
        enable_media_playback: has(Kind::EnableMediaPlayback),
        enable_playback_remuxing: has(Kind::EnablePlaybackRemuxing),
        enable_public_sharing: has(Kind::EnablePublicSharing),
        enable_remote_access: has(Kind::EnableRemoteAccess),
        enable_remote_control_of_other_users: has(Kind::EnableRemoteControlOfOtherUsers),
        enable_shared_device_control: has(Kind::EnableSharedDeviceControl),
        enable_subtitle_management: has(Kind::EnableSubtitleManagement),
        enable_sync_transcoding: has(Kind::EnableSyncTranscoding),
        enable_user_preference_access: user.enable_user_preference_access,
        enable_video_playback_transcoding: has(Kind::EnableVideoPlaybackTranscoding),
        enabled_channels: Some(guids(user, "EnabledChannels")),
        enabled_devices: Some(strings(user, "EnabledDevices")),
        enabled_folders: Some(guids(user, "EnabledFolders")),
        force_remote_source_transcoding: has(Kind::ForceRemoteSourceTranscoding),
        invalid_login_attempt_count: user.invalid_login_attempt_count,
        is_administrator: has(Kind::IsAdministrator),
        is_disabled: has(Kind::IsDisabled),
        is_hidden: has(Kind::IsHidden),
        login_attempts_before_lockout: user.login_attempts_before_lockout.unwrap_or(-1),
        max_active_sessions: user.max_active_sessions,
        max_parental_rating: user.max_parental_rating_score,
        max_parental_sub_rating: user.max_parental_rating_sub_score,
        password_reset_provider_id: user.password_reset_provider_id.clone(),
        remote_client_bitrate_limit: user.remote_client_bitrate_limit.unwrap_or(0),
        sync_play_access: user
            .sync_play_access
            .parse()
            .unwrap_or(SyncPlayUserAccessType::CreateAndJoinGroups),
    }
}

fn access_schedules(user: &UserDetails) -> Vec<AccessSchedule> {
    user.access_schedules
        .iter()
        .map(|stored| AccessSchedule {
            day_of_week: stored
                .schedule
                .day_of_week
                .as_str()
                .parse()
                .unwrap_or(DynamicDayOfWeek::Everyday),
            end_hour: stored.schedule.end_hour,
            id: i32::try_from(stored.id).unwrap_or(i32::MAX),
            start_hour: stored.schedule.start_hour,
            user_id: JfGuid::from(user.id),
        })
        .collect()
}
