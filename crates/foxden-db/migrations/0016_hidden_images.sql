-- Library artwork an administrator deleted: the files stay (ADR 0018),
-- scans leave these images out.
CREATE TABLE hidden_images (
    item_id     uuid NOT NULL REFERENCES items (id) ON DELETE CASCADE,
    image_type  text NOT NULL,
    path        text NOT NULL,
    PRIMARY KEY (item_id, image_type, path)
);
