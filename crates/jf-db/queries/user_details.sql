SELECT
    u.id, u.username, u.password_hash, u.enable_auto_login,
    u.last_login_date, u.last_activity_date, u.profile_image_path, u.profile_image_modified,
    u.subtitle_mode, u.hide_played_in_latest, u.enable_local_password,
    u.play_default_audio_track, u.display_collections_view,
    u.display_missing_episodes, u.audio_language_preference,
    u.remember_audio_selections, u.enable_next_episode_auto_play,
    u.remember_subtitle_selections, u.subtitle_language_preference,
    u.cast_receiver_id, u.max_parental_rating_score,
    u.max_parental_rating_sub_score, u.enable_user_preference_access,
    u.remote_client_bitrate_limit, u.authentication_provider_id,
    u.password_reset_provider_id, u.invalid_login_attempt_count,
    u.login_attempts_before_lockout, u.max_active_sessions, u.sync_play_access,
    a.permissions AS "permissions!",
    ARRAY(SELECT s.id FROM access_schedules s WHERE s.user_id = u.id ORDER BY s.id)
        AS "schedule_ids!",
    a.schedule_days AS "schedule_days!",
    a.schedule_starts AS "schedule_starts!",
    a.schedule_ends AS "schedule_ends!",
    coalesce(
        (SELECT jsonb_object_agg(p.kind, to_jsonb(p.values)) FROM user_preferences p WHERE p.user_id = u.id),
        '{}'::jsonb
    ) AS "preferences!"
FROM users u
JOIN user_access a ON a.id = u.id
WHERE u.id = ANY($1)
ORDER BY u.internal_id
