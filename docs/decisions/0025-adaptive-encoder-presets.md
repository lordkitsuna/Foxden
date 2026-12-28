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

## Notes

- 2026-12-06 (P12.3a7a): the speed reading, the learned speeds
  (`<data>/data/encoder-speeds.txt`, keyed by output height class, source
  codec, encoder, preset and other encodes running; the first line names
  CPU, cores and ffmpeg version, and a different host starts empty) and
  the starting preset are built. Settings in `transcoding.toml`:
  `AdaptiveEncoderPreset` (off) and `AdaptivePresetMargin` (2, at least
  1.2). The ladder runs from Jellyfin's default for the request
  (veryfast for HLS, superfast for progressive and event playlists) to
  medium, the floor: with Jellyfin's x264 options slower presets gain
  nothing (docs/performance.md). A preset is taken when its learned speed
  keeps the margin; the next one is tried once the last known one runs
  at 1.25 × the margin.
- Benchmarks on the 2-core dev container (docs/performance.md): medium
  keeps 3.07× at 720p and veryfast only 1.94× at 1080p, so the learned
  choice is medium for 720p and veryfast for 1080p; medium gains
  0.3–0.5 dB PSNR over veryfast. No preset fell below real time, but only
  single encodes were measured: the setting stays off by default until a
  host with concurrent encodes confirms the per-load buckets keep the
  margin.
- Speeds are learned only from file sources, from ffmpeg's report once
  10 s of output exist and before the throttler first pauses the job
  (`speed=` is an average since the start, so a pause would drag it
  down).
- 2026-12-07 (P12.3a7b): preset changes during playback are built
  behind `AdaptivePresetDuringPlayback` (off) and
  `AdaptivePresetHoldSeconds` (60), for HLS VOD x264 encodes with no
  configured preset (foxden-media `PlaybackSteps`). Judged on each segment
  request: one step slower after the hold when the encode runs at 1.5 ×
  the margin (or was throttled far ahead) with no more encodes than at
  its start and the next preset not known to fall short, and only with
  two complete segments ahead of the client; one step faster as soon as
  more encodes run, or after a third of the hold when its speed of the
  last seconds is under the margin. The change restarts ffmpeg at the
  segment being written, as a seek restart does. A seek starts again
  from the learned starting preset.
- x264's picture parameter set holds the preset's reference count
  (veryfast 1, faster and fast 2, medium 3), and fMP4 clients (and
  hls.js) keep the parameter sets of the first header, so steppable
  encodes pin `ref=1` (veryfast's own: the first encode is Jellyfin's
  exactly). Then veryfast to medium write byte-identical headers, and
  medium keeps most of its gain (docs/performance.md). x265's parameter
  sets differ more between presets, so x265 encodes do not change
  during playback. Speeds learned with the pin are kept under the same
  keys as the others (slightly optimistic for unpinned slow presets).
- 2026-12-06: on by default at the user's request (`AdaptiveEncoderPreset`
  and `AdaptivePresetDuringPlayback` both true): most servers have far
  more headroom than the 2-core dev container, and without learned
  speeds the first encodes run at Jellyfin's own presets. With changes
  during playback on, HLS x264 encodes pin `ref=1` (veryfast's own, so
  the first encode is still Jellyfin's exactly).
- 2026-12-19: the learned speeds are also keyed by the number of
  segment-parallel workers (ADR 0024; 1 for one ffmpeg, which lines
  written before then are read as). A group's speed is each worker's,
  so the margin (still 2 by default) means the same for both: the
  segment the client waits for is written at that many times real time.
  "Other encodes running" counts only jobs whose ffmpeg still runs.
- 2026-12-19: for segment-parallel groups the margin is applied per
  worker as `max(margin / workers, 1.25)`, at most the margin itself
  (ADR 0024). The default 2 then asks 1.25× of each of 2 or more workers.
- 2026-12-19: x265's ladder leaves out faster. Under Jellyfin's x265
  options (`subme=3`, `merange=25`, `me=star`, `rc-lookahead=10`, the CU
  and TU sizes, ...) faster sets nothing veryfast does not, and the
  output is byte-identical. This was seen on a test server's x265 4.4 and
  on jellyfin-ffmpeg 7.1's. Fast (three reference frames) and medium
  (rd 3, adaptive B-frames, intra blocks in B-frames) differ. The
  playback steps stay x264-only and keep the whole ladder.
- 2026-12-27 (P35): those x265 options come only with a preset set, the
  administrator's or the plan's, below ultrafast: Jellyfin's
  `EncoderPreset < ultrafast` is false for none. An adaptive choice
  sets one, so the ladder above is unchanged; an encode with no preset
  at all (adaptive presets off or a stream source, nothing configured)
  now gets x265's own veryfast options, as in Jellyfin.
