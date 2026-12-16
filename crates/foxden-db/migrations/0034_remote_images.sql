-- Pictures of remote libraries, kept by the rustpiped sync (ADR 0010).
ALTER TABLE item_images DROP CONSTRAINT item_images_source_check;
ALTER TABLE item_images ADD CONSTRAINT item_images_source_check
    CHECK (source IN ('Folder', 'Embedded', 'Nfo', 'Uploaded', 'Remote'));
