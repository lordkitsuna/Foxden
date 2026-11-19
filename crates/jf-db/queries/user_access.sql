SELECT
    id, username,
    is_administrator, is_hidden, is_disabled, enable_shared_device_control,
    enable_remote_access, enable_live_tv_management, enable_live_tv_access,
    enable_media_playback, enable_audio_playback_transcoding,
    enable_video_playback_transcoding, enable_content_deletion,
    enable_content_downloading, enable_sync_transcoding, enable_media_conversion,
    enable_all_devices, enable_all_channels, enable_all_folders,
    enable_public_sharing, enable_remote_control_of_other_users,
    enable_playback_remuxing, force_remote_source_transcoding,
    enable_collection_management, enable_subtitle_management,
    enable_lyric_management,
    ARRAY(SELECT day_of_week FROM access_schedules s WHERE s.user_id = users.id ORDER BY s.id)
        AS "schedule_days!",
    ARRAY(SELECT start_hour FROM access_schedules s WHERE s.user_id = users.id ORDER BY s.id)
        AS "schedule_starts!",
    ARRAY(SELECT end_hour FROM access_schedules s WHERE s.user_id = users.id ORDER BY s.id)
        AS "schedule_ends!"
FROM users
WHERE id = $1
