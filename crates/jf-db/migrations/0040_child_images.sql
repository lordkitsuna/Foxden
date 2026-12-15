-- A folder's primary image taken from a child's (P23.4c).
ALTER TABLE item_images DROP CONSTRAINT item_images_source_check;
ALTER TABLE item_images ADD CONSTRAINT item_images_source_check
    CHECK (source IN ('Folder', 'Embedded', 'Nfo', 'Uploaded', 'Remote', 'Child'));
