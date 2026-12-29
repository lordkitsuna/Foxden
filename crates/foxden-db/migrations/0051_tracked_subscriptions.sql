-- ADR 0083: the channels (series of a user's own libraries) a user
-- chose to see in the home screen's Next Up; the others stay out of it.
CREATE TABLE tracked_series (
    user_id    uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    item_id    uuid NOT NULL REFERENCES items (id) ON DELETE CASCADE,
    tracked_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, item_id)
);

-- The most next videos the tracked channels give the home screen's
-- Next Up.
ALTER TABLE rustpiped_accounts
    ADD COLUMN home_next_up_limit integer NOT NULL DEFAULT 2
        CHECK (home_next_up_limit BETWEEN 0 AND 100);
