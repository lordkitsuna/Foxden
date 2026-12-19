# 0024. Segment-parallel software encoding

## Context

On hosts without the GPU pipeline (Phase 16), video transcodes run one
jellyfin-ffmpeg process with libx264 per playback, as in Jellyfin. One
x264 at Jellyfin's live presets stops scaling well past a dozen or so
cores, and slower encoders (x265, SVT-AV1) cannot keep up live at all on
many hosts. Av1an shows that chunk-parallel encoding fills large CPUs,
but it is an offline tool (a whole-file scene pass, VapourSynth, encoder
executables, concatenation), so it cannot serve a live stream. HLS
already cuts the output into independent segments with forced keyframes
at fixed boundaries (P12.3a2).

## Decision

- Add an optional segment-parallel mode for software HLS encodes (P12.3a6): several ffmpeg workers each encode a consecutive range of
  segments, seeking to their own start, writing into the one playlist's
  segment names, so the client sees an ordinary HLS stream.
- It sits behind a `transcoding.toml` setting, off by default until
  benchmarks on a large source show it helps (startup, seeking, x265 and
  SVT-AV1 at real time); the worker count follows the cores free.
- The throttler, segment cleaner, kill timer and progress treat the
  workers of one playback as one job.
- We do not depend on Av1an; the idea is reused, not the tool.

## Consequences

Each worker decodes from its own seek point (more CPU and memory than one
process), and rate control works per range. Several concurrent viewers
gain little, since cores are already shared between their jobs. Hosts
with the GPU pipeline do not use it.

## Notes

- 2026-12-07: measured on the 2-core dev container (docs/performance.md):
  two workers took twice as long to the first segment and no less to
  segment 20, with the same CPU. The step waits for a host with many
  cores to benchmark on; it stays off by default whatever the outcome
  until such numbers favour it.
- 2026-12-06 (P12.3a6a, P12.3a6b): built, and on by default at the
  user's request: most servers have far more cores than the dev
  container. `SegmentParallelWorkers` 0 (the default) gives one worker
  per 8 cores, at most 4, divided among the encodes already running, so
  hosts under 16 cores keep one ffmpeg; `SegmentParallelChunkSeconds`
  (60) sets the chunk length. Groups run HLS VOD video encodes with more
  than one chunk left; each worker gets the cores divided by the workers
  as `-threads`. Chunks seek exactly and end with `-to` so that they meet
  on the segment grid (docs/pitfalls.md). Groups do not learn speeds or
  change presets during playback (ADR 0025), since one worker's speed is
  not the playback's. Still unmeasured on a many-core host.
- 2026-12-06: the automatic count is configurable, at the user's
  request, for servers with one or two viewers that would rather spend
  more cores on each playback: `SegmentParallelCoresPerWorker` (8) and
  `SegmentParallelMaxWorkers` (4), both at least 1. The count now uses
  physical cores (distinct package and core ids in `/proc/cpuinfo`,
  hyperthreads once; the logical count where that is unreadable), since
  encoders scale with those; `-threads` still divides the logical cores.
- 2026-12-19: "encodes already running" counts only jobs whose ffmpeg
  still runs (`TranscodeManager::running_encodes`). A job whose ffmpeg
  has finished stays listed until its client says it stopped (its files
  are still served, as in Jellyfin), and a client that never says so
  leaves it there for good. Counting those, a 24-core host that had
  finished a few encodes divided its 3 workers by 2 to 4 and ran every
  later playback as one ffmpeg; the learned speeds (ADR 0025) and
  preset steps were keyed by the same inflated count.
- 2026-12-19: groups learn their speed and start at a learned preset
  (ADR 0025), at the user's request; they still do not change preset
  during playback. The speed kept is each worker's, not the group's
  total. The segment at the client is always written by one worker, so
  at the start of playback and after a seek, the client waits on that
  worker alone. A group of three at 2× in total would stall the first
  chunk at 0.67× each, so the margin applies per worker. It is measured
  from the segments completed while every worker runs, before the
  throttler first pauses the job, once each worker has completed 10
  (a count taken while each worker is part way through a segment is
  off by up to one per worker). It is kept under its own key, with the
  worker count (`SpeedKey::workers`, 1 for one ffmpeg), because each
  worker has only its share of the cores.
- 2026-12-19, measured on a 24-core host (3 workers, 1080p 10-bit
  H.264 source): x265 at veryfast ran 2.75× per worker (about 8.7× in
  total, against 2.3× for one ffmpeg), x264 at veryfast 6.6× per worker.
  At the user's request, a group's starting preset is now chosen less
  strictly than the earlier note set: each worker keeps 1.25× (the chunk
  at the client must outrun playback, with a quarter to spare) and the
  workers together keep the margin (`AdaptivePresets::for_workers`,
  never stricter than for one ffmpeg). A stall is possible only while
  the client is still in the first chunk, so a quarter to spare is
  enough. Spending the 5 seconds of start-up the user allowed would only
  bring each worker down to about 0.92×.
- 2026-12-19: x265 takes its thread pool from the cores, not from
  `-threads`, so each worker built a pool of every core. A worker's x265
  options now end with `pools=<its threads>`.
