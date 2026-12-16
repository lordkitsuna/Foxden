-- Users, permissions, preferences, access schedules, API keys and devices.
-- Mirrors Jellyfin's User/Permission/Preference/AccessSchedule/ApiKey/Device/
-- DeviceOptions entities (src/Jellyfin.Database/.../Entities) with Postgres
-- types: timestamptz, uuid, text[] instead of pipe-joined strings, one row per
-- permission keyed by name.

CREATE TABLE users (
    id                              uuid PRIMARY KEY,
    -- Jellyfin's InternalId: a small stable number per user.
    internal_id                     bigint GENERATED ALWAYS AS IDENTITY UNIQUE,
    username                        text NOT NULL CHECK (char_length(username) BETWEEN 1 AND 255),
    password_hash                   text,
    must_update_password            boolean NOT NULL DEFAULT false,
    authentication_provider_id      text NOT NULL,
    password_reset_provider_id      text NOT NULL,
    invalid_login_attempt_count     integer NOT NULL DEFAULT 0,
    login_attempts_before_lockout   integer,
    max_active_sessions             integer NOT NULL DEFAULT 0,
    last_activity_date              timestamptz,
    last_login_date                 timestamptz,
    audio_language_preference       text,
    subtitle_language_preference    text,
    subtitle_mode                   text NOT NULL DEFAULT 'Default'
        CHECK (subtitle_mode IN ('Default', 'Always', 'OnlyForced', 'None', 'Smart')),
    play_default_audio_track        boolean NOT NULL DEFAULT true,
    display_missing_episodes        boolean NOT NULL DEFAULT false,
    display_collections_view        boolean NOT NULL DEFAULT false,
    enable_local_password           boolean NOT NULL DEFAULT false,
    hide_played_in_latest           boolean NOT NULL DEFAULT true,
    remember_audio_selections       boolean NOT NULL DEFAULT true,
    remember_subtitle_selections    boolean NOT NULL DEFAULT true,
    enable_next_episode_auto_play   boolean NOT NULL DEFAULT true,
    enable_auto_login               boolean NOT NULL DEFAULT false,
    enable_user_preference_access   boolean NOT NULL DEFAULT true,
    max_parental_rating_score       integer,
    max_parental_rating_sub_score   integer,
    remote_client_bitrate_limit     integer,
    sync_play_access                text NOT NULL DEFAULT 'CreateAndJoinGroups'
        CHECK (sync_play_access IN ('CreateAndJoinGroups', 'JoinGroups', 'None')),
    cast_receiver_id                text CHECK (char_length(cast_receiver_id) <= 32),
    profile_image_path              text,
    profile_image_modified          timestamptz,
    created_at                      timestamptz NOT NULL DEFAULT now()
);

-- Usernames are unique ignoring case (Jellyfin's NormalizedUsername).
CREATE UNIQUE INDEX users_username_ci ON users (lower(username));

CREATE TABLE user_permissions (
    user_id uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    kind    text NOT NULL CHECK (kind IN (
        'IsAdministrator', 'IsHidden', 'IsDisabled', 'EnableSharedDeviceControl',
        'EnableRemoteAccess', 'EnableLiveTvManagement', 'EnableLiveTvAccess',
        'EnableMediaPlayback', 'EnableAudioPlaybackTranscoding',
        'EnableVideoPlaybackTranscoding', 'EnableContentDeletion',
        'EnableContentDownloading', 'EnableSyncTranscoding', 'EnableMediaConversion',
        'EnableAllDevices', 'EnableAllChannels', 'EnableAllFolders',
        'EnablePublicSharing', 'EnableRemoteControlOfOtherUsers',
        'EnablePlaybackRemuxing', 'ForceRemoteSourceTranscoding',
        'EnableCollectionManagement', 'EnableSubtitleManagement',
        'EnableLyricManagement'
    )),
    value   boolean NOT NULL,
    PRIMARY KEY (user_id, kind)
);

CREATE TABLE user_preferences (
    user_id uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    kind    text NOT NULL CHECK (kind IN (
        'BlockedTags', 'BlockedChannels', 'BlockedMediaFolders', 'EnabledDevices',
        'EnabledChannels', 'EnabledFolders', 'EnableContentDeletionFromFolders',
        'LatestItemExcludes', 'MyMediaExcludes', 'GroupedFolders',
        'BlockUnratedItems', 'OrderedViews', 'AllowedTags'
    )),
    -- Jellyfin stores these pipe-joined in one string.
    values  text[] NOT NULL DEFAULT '{}',
    PRIMARY KEY (user_id, kind)
);

CREATE TABLE access_schedules (
    id          bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    user_id     uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    day_of_week text NOT NULL CHECK (day_of_week IN (
        'Sunday', 'Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday',
        'Saturday', 'Everyday', 'Weekday', 'Weekend'
    )),
    start_hour  double precision NOT NULL CHECK (start_hour >= 0 AND start_hour <= 24),
    end_hour    double precision NOT NULL CHECK (end_hour >= 0 AND end_hour <= 24)
);

CREATE INDEX access_schedules_user ON access_schedules (user_id);

-- API keys are listed with their token by /Auth/Keys, so tokens are stored
-- as issued (as Jellyfin does).
CREATE TABLE api_keys (
    id                 bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    name               text NOT NULL CHECK (char_length(name) <= 64),
    access_token       text NOT NULL UNIQUE,
    date_created       timestamptz NOT NULL DEFAULT now(),
    date_last_activity timestamptz NOT NULL DEFAULT now()
);

-- A logged-in client session token (Jellyfin's Device entity).
CREATE TABLE devices (
    id                 bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    user_id            uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    access_token       text NOT NULL UNIQUE,
    app_name           text NOT NULL CHECK (char_length(app_name) <= 64),
    app_version        text NOT NULL CHECK (char_length(app_version) <= 32),
    device_name        text NOT NULL CHECK (char_length(device_name) <= 64),
    device_id          text NOT NULL CHECK (char_length(device_id) <= 256),
    is_active          boolean NOT NULL DEFAULT true,
    date_created       timestamptz NOT NULL DEFAULT now(),
    date_modified      timestamptz NOT NULL DEFAULT now(),
    date_last_activity timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX devices_device_id ON devices (device_id);
CREATE INDEX devices_user_device ON devices (user_id, device_id);

-- Per-device settings, keyed by the client's device id.
CREATE TABLE device_options (
    device_id   text PRIMARY KEY,
    custom_name text
);
