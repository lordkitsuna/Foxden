-- ADR 0019: what each playback decision came to and why, per source of a
-- play session, for the dashboard and the safe retry. Pruned by age.
CREATE TABLE playback_decisions (
    id                bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    play_session_id   text NOT NULL,
    user_id           uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    device_id         text,
    item_id           uuid NOT NULL,
    media_source_id   text NOT NULL,
    -- DirectPlay, DirectStream or Transcode.
    play_method       text NOT NULL,
    -- Jellyfin's TranscodeReason names.
    transcode_reasons text[] NOT NULL,
    -- Our decision layers that changed the outcome (ADR 0011, ADR 0019).
    layers            text[] NOT NULL,
    decided_at        timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX playback_decisions_decided_at ON playback_decisions (decided_at);
CREATE INDEX playback_decisions_device ON playback_decisions (device_id, decided_at DESC);
CREATE INDEX playback_decisions_session ON playback_decisions (play_session_id);
