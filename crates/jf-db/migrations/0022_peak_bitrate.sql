-- ADR 0019: the highest bitrate over a few seconds, measured by the probe
-- (MP4 and Matroska). Files are probed again to fill it.
ALTER TABLE item_files ADD COLUMN peak_bitrate integer;
UPDATE item_files SET file_modified = NULL;
