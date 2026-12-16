-- Measured loudness (P23.8c): tracks and albums, kept apart from what a
-- scan writes so a rescan keeps it. A value goes when what it measured
-- changes: a track's file, or the tracks of an album.
CREATE TABLE item_loudness (
    item_id uuid PRIMARY KEY REFERENCES items (id) ON DELETE CASCADE,
    lufs    real NOT NULL
);

INSERT INTO item_loudness (item_id, lufs)
SELECT item_id, lufs FROM audio_items WHERE lufs IS NOT NULL;
ALTER TABLE audio_items DROP COLUMN lufs;

-- A track's file changed: its value and its album's go.
CREATE FUNCTION item_loudness_file_changed() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    DELETE FROM item_loudness
    WHERE item_id = NEW.item_id
       OR item_id = (SELECT parent_id FROM items WHERE id = NEW.item_id AND kind = 'Audio');
    RETURN NULL;
END
$$;

CREATE TRIGGER item_files_loudness_on_change
    AFTER UPDATE OF size, file_modified ON item_files
    FOR EACH ROW
    WHEN (OLD.size IS DISTINCT FROM NEW.size
          OR OLD.file_modified IS DISTINCT FROM NEW.file_modified)
    EXECUTE FUNCTION item_loudness_file_changed();

-- A track joined or left an album: the album's value goes.
CREATE FUNCTION item_loudness_track_moved() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP <> 'INSERT' THEN
        DELETE FROM item_loudness WHERE item_id = OLD.parent_id;
    END IF;
    IF TG_OP <> 'DELETE' THEN
        DELETE FROM item_loudness WHERE item_id = NEW.parent_id;
    END IF;
    RETURN NULL;
END
$$;

CREATE TRIGGER items_loudness_on_insert
    AFTER INSERT ON items
    FOR EACH ROW WHEN (NEW.kind = 'Audio' AND NEW.parent_id IS NOT NULL)
    EXECUTE FUNCTION item_loudness_track_moved();

CREATE TRIGGER items_loudness_on_move
    AFTER UPDATE OF parent_id ON items
    FOR EACH ROW WHEN (NEW.kind = 'Audio' AND OLD.parent_id IS DISTINCT FROM NEW.parent_id)
    EXECUTE FUNCTION item_loudness_track_moved();

CREATE TRIGGER items_loudness_on_delete
    AFTER DELETE ON items
    FOR EACH ROW WHEN (OLD.kind = 'Audio' AND OLD.parent_id IS NOT NULL)
    EXECUTE FUNCTION item_loudness_track_moved();
