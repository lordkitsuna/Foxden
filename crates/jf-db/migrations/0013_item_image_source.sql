-- Where each item image came from (`ImageSource`): scans rebuild folder
-- artwork and keep the others until their source is read again.
ALTER TABLE item_images
    ADD COLUMN source text NOT NULL DEFAULT 'Folder'
        CHECK (source IN ('Folder', 'Embedded', 'Nfo'));
