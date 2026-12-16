-- Collection, playlist and genre images made by the server (P23.4d).
ALTER TABLE item_images DROP CONSTRAINT item_images_source_check;
ALTER TABLE item_images ADD CONSTRAINT item_images_source_check
    CHECK (source IN ('Folder', 'Embedded', 'Nfo', 'Uploaded', 'Remote', 'Child', 'Collage'));
