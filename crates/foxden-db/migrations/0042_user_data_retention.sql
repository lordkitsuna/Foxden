-- User data whose key no item uses any more gets a retention date
-- (P23.8a); `UserDataRepository::prune_detached` deletes it once that
-- date is old enough. The date is set again at each removal, and pruning
-- checks again that no item uses the key, so data an item takes back
-- is never lost.
CREATE FUNCTION user_data_mark_detached() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    UPDATE user_data ud SET retention_date = now()
    FROM (SELECT DISTINCT user_data_key AS data_key FROM gone_items) gone
    WHERE ud.data_key = gone.data_key
      AND NOT EXISTS (SELECT 1 FROM items i WHERE i.user_data_key = gone.data_key);
    RETURN NULL;
END
$$;

CREATE TRIGGER items_mark_detached_user_data_on_delete
    AFTER DELETE ON items
    REFERENCING OLD TABLE AS gone_items
    FOR EACH STATEMENT EXECUTE FUNCTION user_data_mark_detached();

-- A key an item gives up when it takes another (an edited provider id).
CREATE FUNCTION user_data_mark_detached_key() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    UPDATE user_data SET retention_date = now()
    WHERE data_key = OLD.user_data_key
      AND NOT EXISTS (SELECT 1 FROM items i WHERE i.user_data_key = OLD.user_data_key);
    RETURN NULL;
END
$$;

CREATE TRIGGER items_mark_detached_user_data_on_update
    AFTER UPDATE OF user_data_key ON items
    FOR EACH ROW WHEN (OLD.user_data_key IS DISTINCT FROM NEW.user_data_key)
    EXECUTE FUNCTION user_data_mark_detached_key();

-- The triggers find a key's data (a cascaded delete fires once per
-- parent); pruning looks for old dates.
CREATE INDEX user_data_key ON user_data (data_key);
CREATE INDEX user_data_retention ON user_data (retention_date)
    WHERE retention_date IS NOT NULL;
