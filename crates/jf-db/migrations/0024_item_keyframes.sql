-- ADR 0019 / P11.1b: each video's keyframe times, read by the probe at scan
-- time, for HLS segment planning (Jellyfin's KeyframeData table). Files
-- are probed again to fill it.
CREATE TABLE item_keyframes (
    item_id              uuid PRIMARY KEY REFERENCES items (id) ON DELETE CASCADE,
    total_duration_ticks bigint NOT NULL,
    keyframe_ticks       bigint[] NOT NULL
);
UPDATE item_files SET file_modified = NULL;
