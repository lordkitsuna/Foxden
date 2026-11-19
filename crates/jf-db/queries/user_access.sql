SELECT
    id AS "id!", username AS "username!", permissions AS "permissions!",
    schedule_days AS "schedule_days!", schedule_starts AS "schedule_starts!",
    schedule_ends AS "schedule_ends!"
FROM user_access
WHERE id = $1
