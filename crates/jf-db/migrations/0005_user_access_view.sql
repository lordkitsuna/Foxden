-- Database audit (P4.2f): what authorization needs about a user, shared by
-- the user lookup and the token → device + user lookup (one query per
-- authenticated request). Permissions are the names of the enabled ones.

CREATE VIEW user_access AS
SELECT
    u.id,
    u.username,
    array_remove(ARRAY[
        CASE WHEN u.is_administrator THEN 'IsAdministrator' END,
        CASE WHEN u.is_hidden THEN 'IsHidden' END,
        CASE WHEN u.is_disabled THEN 'IsDisabled' END,
        CASE WHEN u.enable_shared_device_control THEN 'EnableSharedDeviceControl' END,
        CASE WHEN u.enable_remote_access THEN 'EnableRemoteAccess' END,
        CASE WHEN u.enable_live_tv_management THEN 'EnableLiveTvManagement' END,
        CASE WHEN u.enable_live_tv_access THEN 'EnableLiveTvAccess' END,
        CASE WHEN u.enable_media_playback THEN 'EnableMediaPlayback' END,
        CASE WHEN u.enable_audio_playback_transcoding THEN 'EnableAudioPlaybackTranscoding' END,
        CASE WHEN u.enable_video_playback_transcoding THEN 'EnableVideoPlaybackTranscoding' END,
        CASE WHEN u.enable_content_deletion THEN 'EnableContentDeletion' END,
        CASE WHEN u.enable_content_downloading THEN 'EnableContentDownloading' END,
        CASE WHEN u.enable_sync_transcoding THEN 'EnableSyncTranscoding' END,
        CASE WHEN u.enable_media_conversion THEN 'EnableMediaConversion' END,
        CASE WHEN u.enable_all_devices THEN 'EnableAllDevices' END,
        CASE WHEN u.enable_all_channels THEN 'EnableAllChannels' END,
        CASE WHEN u.enable_all_folders THEN 'EnableAllFolders' END,
        CASE WHEN u.enable_public_sharing THEN 'EnablePublicSharing' END,
        CASE WHEN u.enable_remote_control_of_other_users THEN 'EnableRemoteControlOfOtherUsers' END,
        CASE WHEN u.enable_playback_remuxing THEN 'EnablePlaybackRemuxing' END,
        CASE WHEN u.force_remote_source_transcoding THEN 'ForceRemoteSourceTranscoding' END,
        CASE WHEN u.enable_collection_management THEN 'EnableCollectionManagement' END,
        CASE WHEN u.enable_subtitle_management THEN 'EnableSubtitleManagement' END,
        CASE WHEN u.enable_lyric_management THEN 'EnableLyricManagement' END
    ], NULL) AS permissions,
    ARRAY(SELECT s.day_of_week FROM access_schedules s WHERE s.user_id = u.id ORDER BY s.id)
        AS schedule_days,
    ARRAY(SELECT s.start_hour FROM access_schedules s WHERE s.user_id = u.id ORDER BY s.id)
        AS schedule_starts,
    ARRAY(SELECT s.end_hour FROM access_schedules s WHERE s.user_id = u.id ORDER BY s.id)
        AS schedule_ends
FROM users u;
