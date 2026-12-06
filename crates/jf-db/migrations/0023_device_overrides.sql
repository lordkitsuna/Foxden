-- ADR 0019: what an administrator set for a device over its profile
-- (extra direct play, bitrate and channel limits, layers turned off), as
-- the API's JSON document.
CREATE TABLE device_overrides (
    device_id  text PRIMARY KEY,
    settings   jsonb NOT NULL,
    updated_at timestamptz NOT NULL DEFAULT now()
);
