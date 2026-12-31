-- User data follows the item when a scan gives many items new keys at
-- once, as Jellyfin's stays with the item's id. The row trigger of 0052
-- moved each item's data on its own and kept it where another item now
-- holds the old key: when episodes are renumbered by one (E12 -> E11,
-- E13 -> E12), each episode then showed its neighbour's data. This
-- trigger looks at the whole statement: an old key stays only when an
-- item that kept its key still holds it, and every move is done at
-- once. Otherwise as 0052: a user's data in use at the new key wins, a
-- detached row there gives way, and what no item holds is detached.
DROP TRIGGER items_mark_detached_user_data_on_update ON items;
DROP FUNCTION user_data_mark_detached_key();

CREATE FUNCTION user_data_follow_new_keys() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE
    old_keys text[];
    new_keys text[];
    -- A key no item has (a NUL cannot be stored, U+0001 is never in a
    -- key): moving data waits there while its new key is freed.
    aside constant text := chr(1);
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM old_items o JOIN new_items n ON n.id = o.id
        WHERE o.user_data_key IS DISTINCT FROM n.user_data_key
    ) THEN
        RETURN NULL;
    END IF;

    -- One move per old key and per new key; an old key still held by an
    -- item whose key did not change keeps its data.
    SELECT array_agg(pick.old_key), array_agg(pick.new_key)
    INTO old_keys, new_keys
    FROM (
        SELECT DISTINCT ON (one.new_key) one.old_key, one.new_key
        FROM (
            SELECT DISTINCT ON (o.user_data_key)
                o.user_data_key AS old_key, n.user_data_key AS new_key
            FROM old_items o
            JOIN new_items n ON n.id = o.id
            WHERE o.user_data_key IS DISTINCT FROM n.user_data_key
              AND NOT EXISTS (
                  SELECT 1 FROM items i
                  WHERE i.user_data_key = o.user_data_key
                    AND NOT EXISTS (
                        SELECT 1 FROM old_items oc JOIN new_items nc ON nc.id = oc.id
                        WHERE oc.id = i.id AND oc.user_data_key IS DISTINCT FROM nc.user_data_key
                    )
              )
            ORDER BY o.user_data_key, n.user_data_key
        ) one
        ORDER BY one.new_key, one.old_key
    ) pick;

    IF old_keys IS NOT NULL THEN
        UPDATE user_data ud SET data_key = aside || ud.data_key
        FROM unnest(old_keys) AS m(old_key)
        WHERE ud.data_key = m.old_key;

        DELETE FROM user_data taken
        USING user_data moving, unnest(old_keys, new_keys) AS m(old_key, new_key)
        WHERE moving.data_key = aside || m.old_key
          AND taken.user_id = moving.user_id
          AND taken.data_key = m.new_key
          AND taken.retention_date IS NOT NULL;

        UPDATE user_data moving SET data_key = m.new_key, retention_date = NULL
        FROM unnest(old_keys, new_keys) AS m(old_key, new_key)
        WHERE moving.data_key = aside || m.old_key
          AND NOT EXISTS (
              SELECT 1 FROM user_data taken
              WHERE taken.user_id = moving.user_id AND taken.data_key = m.new_key
          );

        -- What could not move goes back, unless other data took its
        -- place there.
        DELETE FROM user_data left_over
        USING unnest(old_keys) AS m(old_key)
        WHERE left_over.data_key = aside || m.old_key
          AND EXISTS (
              SELECT 1 FROM user_data taken
              WHERE taken.user_id = left_over.user_id AND taken.data_key = m.old_key
          );
        UPDATE user_data ud SET data_key = m.old_key
        FROM unnest(old_keys) AS m(old_key)
        WHERE ud.data_key = aside || m.old_key;
    END IF;

    UPDATE user_data ud SET retention_date = now()
    FROM (
        SELECT DISTINCT o.user_data_key AS data_key
        FROM old_items o
        JOIN new_items n ON n.id = o.id
        WHERE o.user_data_key IS DISTINCT FROM n.user_data_key
    ) gone
    WHERE ud.data_key = gone.data_key
      AND NOT EXISTS (SELECT 1 FROM items i WHERE i.user_data_key = gone.data_key);
    RETURN NULL;
END
$$;

-- Transition tables allow no column list: the trigger runs for every
-- update of items and stops after one look when no key changed.
CREATE TRIGGER items_user_data_follows_new_keys
    AFTER UPDATE ON items
    REFERENCING OLD TABLE AS old_items NEW TABLE AS new_items
    FOR EACH STATEMENT EXECUTE FUNCTION user_data_follow_new_keys();
