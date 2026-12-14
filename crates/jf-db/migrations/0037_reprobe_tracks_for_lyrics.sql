-- Lyrics (Phase 22): a track's lyrics files and the lyrics of its tags
-- become a lyrics stream when it is probed. Tracks probed before are
-- probed once more on the next scan: a stored file without a write time
-- counts as changed.
UPDATE item_files SET file_modified = NULL
WHERE item_id IN (SELECT item_id FROM audio_items);
