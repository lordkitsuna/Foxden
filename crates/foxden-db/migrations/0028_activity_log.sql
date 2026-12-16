-- Jellyfin's ActivityLogs: what happened on the server, for the
-- dashboard. The user id is the empty id for entries without a user; no
-- foreign key, so entries outlive their user, as in Jellyfin.
CREATE TABLE activity_log (
    id            bigserial PRIMARY KEY,
    name          text NOT NULL,
    overview      text,
    short_overview text,
    type          text NOT NULL,
    user_id       uuid NOT NULL,
    item_id       text,
    date_created  timestamptz NOT NULL DEFAULT now(),
    severity      text NOT NULL
);

CREATE INDEX activity_log_by_date ON activity_log (date_created DESC);
