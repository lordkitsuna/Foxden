-- Probe facts that media sources and item DTOs need without loading
-- streams: whether the file has subtitles (`HasSubtitles`) and its
-- MPEG-TS timestamp kind (`Video.Timestamp`). Files are probed again to
-- fill them.
ALTER TABLE item_files
    ADD COLUMN has_subtitles boolean NOT NULL DEFAULT false,
    ADD COLUMN transport_timestamp text CHECK (transport_timestamp IN ('None', 'Zero', 'Valid'));
UPDATE item_files SET file_modified = NULL;
