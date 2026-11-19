SELECT
    d.id, d.user_id, d.access_token, d.app_name, d.app_version, d.device_name,
    d.device_id, d.is_active, d.date_created, d.date_last_activity,
    a.username AS "username!", a.permissions AS "permissions!",
    a.schedule_days AS "schedule_days!", a.schedule_starts AS "schedule_starts!",
    a.schedule_ends AS "schedule_ends!"
FROM devices d
JOIN user_access a ON a.id = d.user_id
WHERE d.access_token = $1
