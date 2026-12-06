-- Probed streams, chapters and attachments are stored from now on
-- (P10.3a). Streams keep the colour range and levels at full precision.
-- Files probed before are probed again on the next scan: their stored
-- modification date no longer matches.
ALTER TABLE media_streams ADD COLUMN color_range text;
ALTER TABLE media_streams ALTER COLUMN level TYPE double precision;
UPDATE item_files SET file_modified = NULL;
