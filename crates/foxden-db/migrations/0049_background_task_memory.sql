-- What background tasks remember between runs so unchanged files are not
-- decoded again (audit 2026-12-25).

-- ADR 0031: each episode's audio fingerprints (chromaprint points, 32-bit
-- little-endian) as they were taken from the file then (its
-- date_modified and run time, which sets the parts' length), so a
-- season with a new episode decodes only that one. A row goes with its
-- item, and when the item's file changes.
CREATE TABLE episode_fingerprints (
    item_id           uuid PRIMARY KEY REFERENCES items (id) ON DELETE CASCADE,
    date_modified     timestamptz NOT NULL,
    run_time_ticks    bigint NOT NULL,
    start_points      bytea NOT NULL,
    end_points        bytea NOT NULL,
    end_offset_ticks  bigint NOT NULL
);

-- Fingerprints hardly compress: stored as they are.
ALTER TABLE episode_fingerprints ALTER COLUMN start_points SET STORAGE EXTERNAL;
ALTER TABLE episode_fingerprints ALTER COLUMN end_points SET STORAGE EXTERNAL;

CREATE FUNCTION episode_fingerprints_file_changed() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    DELETE FROM episode_fingerprints WHERE item_id = NEW.id;
    RETURN NULL;
END
$$;

CREATE TRIGGER items_fingerprints_on_change
    AFTER UPDATE OF date_modified, path ON items
    FOR EACH ROW
    WHEN (NEW.kind = 'Episode'
          AND (OLD.date_modified IS DISTINCT FROM NEW.date_modified
               OR OLD.path IS DISTINCT FROM NEW.path))
    EXECUTE FUNCTION episode_fingerprints_file_changed();

-- Tracks whose loudness could not be measured (Audio Normalization), by
-- the file as it was then (its path and write time): neither the track
-- nor its album is decoded again until the file changes.
CREATE TABLE loudness_failures (
    item_id        uuid PRIMARY KEY REFERENCES items (id) ON DELETE CASCADE,
    path           text NOT NULL,
    file_modified  timestamptz,
    failed_at      timestamptz NOT NULL DEFAULT now()
);
