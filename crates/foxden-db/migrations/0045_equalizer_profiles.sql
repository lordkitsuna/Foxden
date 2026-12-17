-- P23.8p: each user's parametric equalizer profiles (our own; Jellyfin
-- has none). The bands are a JSON array of foxden-core's
-- `EqualizerFilter`; which profile is active is kept per device, by the
-- client.
CREATE TABLE equalizer_profiles (
    id         uuid PRIMARY KEY,
    user_id    uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    name       text NOT NULL CHECK (name <> ''),
    preamp     double precision NOT NULL,
    filters    jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX equalizer_profiles_user ON equalizer_profiles (user_id, name);
