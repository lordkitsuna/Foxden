-- Jellyfin's DeviceOptions has an integer Id, shown by GET /Devices/Options.
ALTER TABLE device_options
    ADD COLUMN id integer GENERATED ALWAYS AS IDENTITY UNIQUE;
