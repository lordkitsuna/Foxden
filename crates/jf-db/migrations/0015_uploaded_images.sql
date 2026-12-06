-- Images uploaded through the API (ADR 0018).
ALTER TABLE item_images DROP CONSTRAINT item_images_source_check;
ALTER TABLE item_images ADD CONSTRAINT item_images_source_check
    CHECK (source IN ('Folder', 'Embedded', 'Nfo', 'Uploaded'));
