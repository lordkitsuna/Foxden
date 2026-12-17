-- P23.8n: a user's audio and subtitle defaults for one library (our own;
-- Jellyfin has only the user's own). A column left NULL follows the
-- user's settings; a row with none set is not kept.
CREATE TABLE library_track_defaults (
    user_id           uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    library_id        uuid NOT NULL REFERENCES libraries (id) ON DELETE CASCADE,
    audio_language    text CHECK (audio_language <> ''),
    subtitle_language text CHECK (subtitle_language <> ''),
    subtitle_mode     text CHECK (subtitle_mode <> ''),
    PRIMARY KEY (user_id, library_id),
    CHECK (num_nonnulls(audio_language, subtitle_language, subtitle_mode) > 0)
);
