-- Tracks LRCLIB had no lyrics for, and when it was asked (P22d2): the
-- "Download missing lyrics" task leaves them for a while.
CREATE TABLE lyrics_misses (
    item_id   uuid PRIMARY KEY REFERENCES items (id) ON DELETE CASCADE,
    missed_at timestamptz NOT NULL
);
