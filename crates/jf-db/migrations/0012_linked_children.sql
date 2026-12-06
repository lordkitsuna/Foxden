-- Playlists and collections (P8.7a, ADR 0016): their ordered children and
-- a playlist's sharing, in rows instead of Jellyfin's XML files.

-- A child has no foreign key: a removed item keeps its place and comes
-- back when a scan finds it again under the same id.
CREATE TABLE linked_children (
    parent_id   uuid NOT NULL REFERENCES items (id) ON DELETE CASCADE,
    position    integer NOT NULL,
    child_id    uuid NOT NULL,
    PRIMARY KEY (parent_id, child_id),
    UNIQUE (parent_id, position)
);
CREATE INDEX linked_children_child ON linked_children (child_id);

CREATE TABLE playlist_access (
    playlist_id     uuid PRIMARY KEY REFERENCES items (id) ON DELETE CASCADE,
    owner_user_id   uuid NOT NULL,
    open_access     boolean NOT NULL
);

CREATE TABLE playlist_shares (
    playlist_id uuid NOT NULL REFERENCES playlist_access (playlist_id) ON DELETE CASCADE,
    user_id     uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    position    integer NOT NULL,
    can_edit    boolean NOT NULL,
    PRIMARY KEY (playlist_id, user_id)
);
