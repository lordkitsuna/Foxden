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
