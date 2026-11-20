# 0009. Own MP4 box reader in jf-probe

## Context

PLAN P5.1 suggested `mp4parse` or the `mp4` crate. jf-probe must report
what ffprobe reports (Jellyfin stores and compares it), from library files
that can be tens of GB on network storage, without reading media data.

- `mp4parse` 0.17 (MPL-2.0) takes only `Read`: it reads through `mdat` to
  find a `moov` stored after it, i.e. the whole file. It skips `chpl` and
  QuickTime chapter tracks and drops handler names, all of which ffprobe
  reports.
- `mp4` 0.14 needs `Read + Seek` but reads every sample table into owned
  structures, fails on several QuickTime sample-entry layouts, and is
  unmaintained.
- ffprobe's numbers come from rules in ffmpeg's `mov.c` (edit lists, stream
  bit rate over the mdhd duration, frame-rate rules, language tables,
  metadata key names), so either crate would still need those rules on top.

## Decision

jf-probe reads ISO BMFF itself: a seeking top-level walk (`mdat` is never
read), `moov` read into memory (capped at 256 MiB) and parsed with a small
bounds-checked cursor. The rules ffprobe applies are ported from ffmpeg
6.1 `mov.c`/`isom.c` (LGPL-2.1+; we port behaviour, not code, and keep
the generated language table's provenance in its file header).

`ProbeResult` mirrors ffprobe's JSON so ffprobe's output deserializes into
the same type when the native probe returns `Unsupported`, and the P5.5
normalizer has one input.

## Consequences

Two seeks and one `moov` read per file; no new dependencies. We own the
parser's correctness: every fixture in `testdata/media` is compared field
by field with ffprobe's output, and malformed sizes fail as `Invalid`
rather than panicking. Fields that need codec bitstreams (profile, level,
pixel format, channel layout, AC-3 bit rate) come in P5.4.
