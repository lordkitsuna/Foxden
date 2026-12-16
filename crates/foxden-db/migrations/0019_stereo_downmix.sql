-- ADR 0011: the devices on which a user asked the server to mix audio
-- down to stereo. A row means on; no row is Jellyfin's behaviour.
CREATE TABLE stereo_downmix_devices (
    user_id   uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    device_id text NOT NULL,
    PRIMARY KEY (user_id, device_id)
);
