-- LRCLIB lyrics (ADR 0067) are opt-in: libraries stored with a list of
-- disabled lyric fetchers get LRCLIB added to it (a library without the
-- list takes the default, which disables it).
UPDATE libraries
SET options = jsonb_set(
    options,
    '{DisabledLyricFetchers}',
    (options -> 'DisabledLyricFetchers') || '"LrcLib Lyrics"'::jsonb
)
WHERE jsonb_typeof(options -> 'DisabledLyricFetchers') = 'array'
  AND NOT (options -> 'DisabledLyricFetchers') ? 'LrcLib Lyrics';
