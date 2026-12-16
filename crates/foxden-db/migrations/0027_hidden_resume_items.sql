-- ADR 0026: series and videos a user dropped from Continue Watching and
-- Next Up, until playback of them starts again.
CREATE TABLE hidden_resume_items (
    user_id   uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    item_id   uuid NOT NULL REFERENCES items (id) ON DELETE CASCADE,
    hidden_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, item_id)
);
