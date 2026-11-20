-- Device tokens are never shown again after login (Jellyfin's
-- DeviceInfoDto.AccessToken is never set), so only their SHA-256 is kept
-- (M1 review, D). API keys stay readable: GET /Auth/Keys lists them.
ALTER TABLE devices ADD COLUMN token_hash bytea;
UPDATE devices SET token_hash = sha256(convert_to(access_token, 'UTF8'));
ALTER TABLE devices
    ALTER COLUMN token_hash SET NOT NULL,
    ADD CONSTRAINT devices_token_hash_key UNIQUE (token_hash),
    DROP COLUMN access_token;
