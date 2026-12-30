-- An item that takes another user data key (a scan computing it anew:
-- an album's MusicBrainz ids from its tracks, a negative number padded
-- as .NET pads it, an edited provider id) takes its data along (P36.6),
-- as Jellyfin keeps an item's data when its keys change. Only when no
-- item keeps the old key; a user's data already at the new key and in
-- use wins, a detached row there gives way. What stays at the old key
-- is marked detached, as before (0042).
CREATE OR REPLACE FUNCTION user_data_mark_detached_key() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF EXISTS (SELECT 1 FROM items i WHERE i.user_data_key = OLD.user_data_key) THEN
        RETURN NULL;
    END IF;
    DELETE FROM user_data taken
    USING user_data moving
    WHERE moving.data_key = OLD.user_data_key
      AND taken.user_id = moving.user_id
      AND taken.data_key = NEW.user_data_key
      AND taken.retention_date IS NOT NULL;
    UPDATE user_data moving
    SET data_key = NEW.user_data_key, retention_date = NULL
    WHERE moving.data_key = OLD.user_data_key
      AND NOT EXISTS (
          SELECT 1 FROM user_data taken
          WHERE taken.user_id = moving.user_id AND taken.data_key = NEW.user_data_key
      );
    UPDATE user_data SET retention_date = now()
    WHERE data_key = OLD.user_data_key;
    RETURN NULL;
END
$$;
