-- ADR 0019 safe retry: the bolder layers each decision took ("Layer:
-- characteristic"), and what a device learned it cannot take.
ALTER TABLE playback_decisions ADD COLUMN bolder text[] NOT NULL DEFAULT '{}';

CREATE TABLE learned_device_limits (
    device_id       text NOT NULL,
    layer           text NOT NULL,
    -- The media characteristic the layer acted on (e.g. mkv:truehd>ac3).
    characteristic  text NOT NULL,
    -- The play session whose failure taught it.
    play_session_id text NOT NULL,
    learned_at      timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (device_id, layer, characteristic)
);
