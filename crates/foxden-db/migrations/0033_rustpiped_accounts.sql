-- P20.9b: libraries one user owns (their rustpiped subscriptions): only
-- that user sees them, whatever their folder access; they are kept as
-- rows, never scanned, and go with the user. Shared libraries keep
-- unique names; an owner's own names are unique among theirs.
ALTER TABLE libraries ADD COLUMN owner_id uuid REFERENCES users (id) ON DELETE CASCADE;
ALTER TABLE libraries DROP CONSTRAINT libraries_name_key;
CREATE UNIQUE INDEX libraries_shared_name ON libraries (name) WHERE owner_id IS NULL;
CREATE UNIQUE INDEX libraries_owned_name ON libraries (owner_id, name) WHERE owner_id IS NOT NULL;

-- A user's link to rustpiped (ADR 0010): the API key, the library their
-- subscriptions fill and the feed position.
CREATE TABLE rustpiped_accounts (
    user_id      uuid PRIMARY KEY REFERENCES users (id) ON DELETE CASCADE,
    api_key      text NOT NULL CHECK (api_key <> ''),
    library_id   uuid UNIQUE REFERENCES libraries (id) ON DELETE SET NULL,
    -- rustpiped's opaque cursor after the last synced feed page.
    feed_cursor  text,
    linked_at    timestamptz NOT NULL DEFAULT now(),
    synced_at    timestamptz
);
