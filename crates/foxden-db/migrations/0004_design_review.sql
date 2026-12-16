-- Design review (P3.6, ADR 0004 addendum):
-- * Search matches Jellyfin: a substring of the clean name (diacritics
--   removed, lowercased; foxden_core::clean_name) or of the original title, so
--   the word-based tsvector goes and trigram indexes serve LIKE '%term%'.
-- * Series and season names are no longer copied onto every episode; they
--   come from the series/season rows, so renames cannot leave stale copies.
-- * Permissions are typed columns with Jellyfin's defaults
--   (UserEntityExtensions.AddDefaultPermissions) instead of key/value rows.

ALTER TABLE items DROP COLUMN search;
ALTER TABLE items DROP COLUMN series_name;
ALTER TABLE items DROP COLUMN season_name;
DROP INDEX items_name_trgm;

ALTER TABLE items ADD COLUMN clean_name text NOT NULL DEFAULT '';
-- Existing rows get an approximation; the application writes the real value.
UPDATE items SET clean_name = lower(name);
CREATE INDEX items_clean_name_trgm ON items USING gin (clean_name gin_trgm_ops);
CREATE INDEX items_original_title_trgm ON items USING gin (lower(original_title) gin_trgm_ops)
    WHERE original_title IS NOT NULL;

ALTER TABLE users
    ADD COLUMN is_administrator boolean NOT NULL DEFAULT false,
    ADD COLUMN is_hidden boolean NOT NULL DEFAULT true,
    ADD COLUMN is_disabled boolean NOT NULL DEFAULT false,
    ADD COLUMN enable_shared_device_control boolean NOT NULL DEFAULT true,
    ADD COLUMN enable_remote_access boolean NOT NULL DEFAULT true,
    ADD COLUMN enable_live_tv_management boolean NOT NULL DEFAULT false,
    ADD COLUMN enable_live_tv_access boolean NOT NULL DEFAULT true,
    ADD COLUMN enable_media_playback boolean NOT NULL DEFAULT true,
    ADD COLUMN enable_audio_playback_transcoding boolean NOT NULL DEFAULT true,
    ADD COLUMN enable_video_playback_transcoding boolean NOT NULL DEFAULT true,
    ADD COLUMN enable_content_deletion boolean NOT NULL DEFAULT false,
    ADD COLUMN enable_content_downloading boolean NOT NULL DEFAULT true,
    ADD COLUMN enable_sync_transcoding boolean NOT NULL DEFAULT true,
    ADD COLUMN enable_media_conversion boolean NOT NULL DEFAULT true,
    ADD COLUMN enable_all_devices boolean NOT NULL DEFAULT true,
    ADD COLUMN enable_all_channels boolean NOT NULL DEFAULT true,
    ADD COLUMN enable_all_folders boolean NOT NULL DEFAULT true,
    ADD COLUMN enable_public_sharing boolean NOT NULL DEFAULT true,
    ADD COLUMN enable_remote_control_of_other_users boolean NOT NULL DEFAULT false,
    ADD COLUMN enable_playback_remuxing boolean NOT NULL DEFAULT true,
    ADD COLUMN force_remote_source_transcoding boolean NOT NULL DEFAULT false,
    ADD COLUMN enable_collection_management boolean NOT NULL DEFAULT false,
    ADD COLUMN enable_subtitle_management boolean NOT NULL DEFAULT false,
    ADD COLUMN enable_lyric_management boolean NOT NULL DEFAULT false;

UPDATE users u SET is_administrator = p.value FROM user_permissions p WHERE p.user_id = u.id AND p.kind = 'IsAdministrator';
UPDATE users u SET is_hidden = p.value FROM user_permissions p WHERE p.user_id = u.id AND p.kind = 'IsHidden';
UPDATE users u SET is_disabled = p.value FROM user_permissions p WHERE p.user_id = u.id AND p.kind = 'IsDisabled';
UPDATE users u SET enable_shared_device_control = p.value FROM user_permissions p WHERE p.user_id = u.id AND p.kind = 'EnableSharedDeviceControl';
UPDATE users u SET enable_remote_access = p.value FROM user_permissions p WHERE p.user_id = u.id AND p.kind = 'EnableRemoteAccess';
UPDATE users u SET enable_live_tv_management = p.value FROM user_permissions p WHERE p.user_id = u.id AND p.kind = 'EnableLiveTvManagement';
UPDATE users u SET enable_live_tv_access = p.value FROM user_permissions p WHERE p.user_id = u.id AND p.kind = 'EnableLiveTvAccess';
UPDATE users u SET enable_media_playback = p.value FROM user_permissions p WHERE p.user_id = u.id AND p.kind = 'EnableMediaPlayback';
UPDATE users u SET enable_audio_playback_transcoding = p.value FROM user_permissions p WHERE p.user_id = u.id AND p.kind = 'EnableAudioPlaybackTranscoding';
UPDATE users u SET enable_video_playback_transcoding = p.value FROM user_permissions p WHERE p.user_id = u.id AND p.kind = 'EnableVideoPlaybackTranscoding';
UPDATE users u SET enable_content_deletion = p.value FROM user_permissions p WHERE p.user_id = u.id AND p.kind = 'EnableContentDeletion';
UPDATE users u SET enable_content_downloading = p.value FROM user_permissions p WHERE p.user_id = u.id AND p.kind = 'EnableContentDownloading';
UPDATE users u SET enable_sync_transcoding = p.value FROM user_permissions p WHERE p.user_id = u.id AND p.kind = 'EnableSyncTranscoding';
UPDATE users u SET enable_media_conversion = p.value FROM user_permissions p WHERE p.user_id = u.id AND p.kind = 'EnableMediaConversion';
UPDATE users u SET enable_all_devices = p.value FROM user_permissions p WHERE p.user_id = u.id AND p.kind = 'EnableAllDevices';
UPDATE users u SET enable_all_channels = p.value FROM user_permissions p WHERE p.user_id = u.id AND p.kind = 'EnableAllChannels';
UPDATE users u SET enable_all_folders = p.value FROM user_permissions p WHERE p.user_id = u.id AND p.kind = 'EnableAllFolders';
UPDATE users u SET enable_public_sharing = p.value FROM user_permissions p WHERE p.user_id = u.id AND p.kind = 'EnablePublicSharing';
UPDATE users u SET enable_remote_control_of_other_users = p.value FROM user_permissions p WHERE p.user_id = u.id AND p.kind = 'EnableRemoteControlOfOtherUsers';
UPDATE users u SET enable_playback_remuxing = p.value FROM user_permissions p WHERE p.user_id = u.id AND p.kind = 'EnablePlaybackRemuxing';
UPDATE users u SET force_remote_source_transcoding = p.value FROM user_permissions p WHERE p.user_id = u.id AND p.kind = 'ForceRemoteSourceTranscoding';
UPDATE users u SET enable_collection_management = p.value FROM user_permissions p WHERE p.user_id = u.id AND p.kind = 'EnableCollectionManagement';
UPDATE users u SET enable_subtitle_management = p.value FROM user_permissions p WHERE p.user_id = u.id AND p.kind = 'EnableSubtitleManagement';
UPDATE users u SET enable_lyric_management = p.value FROM user_permissions p WHERE p.user_id = u.id AND p.kind = 'EnableLyricManagement';

DROP TABLE user_permissions;
