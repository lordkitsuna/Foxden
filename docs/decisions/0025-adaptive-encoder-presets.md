# 0025. Encoder presets that adapt to the host

## Context

Jellyfin encodes software transcodes with a fixed x264 preset (veryfast
for HLS VOD, superfast for progressive and event playlists, or the
admin's `EncoderPreset`), whatever the machine. On a fast host this
leaves quality unused: ffmpeg races ahead (its `speed=` reports several
times real time) until the throttler pauses it. The client fixes the bit
rate and size limits, so the headroom cannot buy more bits, but a slower
preset gives better pictures at the same bit-rate cap. When other jobs
start, the headroom disappears.

## Decision

- Measure: read ffmpeg's `speed=` from progress lines (Jellyfin's
  `JobLogger` ignores it) and record, per host, the encode speed per
  (source resolution class, source codec, output codec, preset), with the
  number of other encodes running at the time.
- Start new software encodes at the slowest preset that has kept a safe
  margin above real time on this host under similar load, never slower
  than a floor and never faster than Jellyfin's default would be; with no
  history, Jellyfin's default. No restart is needed for this part.
- Optionally (a second setting), change the preset during playback at a
  segment boundary: restart the encoder at the next segment as a seek
  does, stepping up only with a sustained margin and stepping down as
  soon as speed or total host load says so, with hysteresis between
  steps.
- An admin's explicit `EncoderPreset` wins over both. Every choice is
  logged with its reason, like backend declines.
- Behind `transcoding.toml` settings; adaptive start on by default only
  after benchmarks show it never drops below real time on the test
  sources; mid-playback changes off by default.

## Consequences

Better quality on hosts with spare CPU and no change on busy ones.
Mid-playback restarts cost a segment's worth of encoder start-up; the
restart reuses the seek path, so a failure there would also show in
seeking. The learned speeds are host data (a table or file in the data
folder) and are dropped when ffmpeg or the CPU changes. The GPU pipeline
(Phase 16) has its own presets and does not use this.
