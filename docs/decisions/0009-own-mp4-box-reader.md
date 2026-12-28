# 0009. Own container readers in foxden-probe

## Context

P5.1 suggested `mp4parse` or the `mp4` crate. foxden-probe must report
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

foxden-probe reads ISO BMFF itself: a seeking top-level walk (`mdat` is never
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
by field with the output of jellyfin-ffmpeg 7.1's ffprobe, and malformed sizes fail as `Invalid`
rather than panicking. Fields that need codec bitstreams (profile, level,
pixel format, channel layout, AC-3 bit rate) come in P5.4.

## Matroska (P5.2)

The same approach for Matroska/WebM: an EBML reader that walks the
segment's top-level elements up to the first cluster and follows the seek
heads for the rest (Tags, Chapters, Attachments stored after the media);
attachment data and block payloads are skipped. Rules come from ffmpeg 6.1
`matroskadec.c` and `demux.c` (track defaults, codec id prefixes, tag key
naming, chapter filtering, `estimate_timings`). Existing Rust crates
(`matroska`, `mkv`) either read whole files or drop tags and attachments.

One part is an approximation. ffprobe's per-stream start comes from the
first packet ffmpeg reads while analysing streams, and where that analysis
stops depends on decoder delays. We read block headers from the first
clusters until every track has a block, or until 1 s of stream time or
5 MB have been read. Tracks not reached take the file's start and duration
(`fill_all_stream_timings`), as subtitle tracks that start later do in
ffprobe. With no audio or video track, ffmpeg reads no packets at all, and
neither do we. A sparse track whose first block falls just inside or
outside ffmpeg's real stopping point can differ from ffprobe in
`start_pts`/`duration_ts`; Jellyfin does not use these per-stream values.

## Other containers (P5.3)

The project plan suggested symphonia for the remaining containers. It is
licence-compatible (MPL-2.0), but it reports its own view of a file: tags
renamed to its standard keys, its own duration rules, no chapters or
attached pictures in ffprobe's form. Matching ffprobe would mean porting
ffmpeg's rules on top anyway, and the formats are simple, so:

| Container | Choice | Why |
|---|---|---|
| WAV / RF64 / BW64 | native (P5.3a) | Chunked header; PCM, A-law, µ-law only. Other codecs, ID3 chunks and compressed audio carried as PCM (S/PDIF, DTS) go to ffprobe. |
| FLAC | native (P5.3a) | Metadata blocks: STREAMINFO, Vorbis comments, cue sheet, pictures. |
| MP3 | native (P5.3b) | ID3v1/v2 and Xing/VBRI/LAME headers decide tags and duration. A variable bit rate without a VBR header goes to ffprobe: there the stream bit rate is the average of however many frames ffmpeg happened to parse. Compressed ID3 frames also go to ffprobe. |
| Ogg | native (P5.3c) | Codec headers (Vorbis, Opus, FLAC) plus the last granule position. The start time needs packet durations, so the Vorbis setup-header mode scan and the Opus TOC are ported. Theora, Speex, skeleton, OGM, the old FLAC mapping and chained files go to ffprobe. |
| AVI | ffprobe (decided in P5.3d) | Sizes and rates are in `hdrl`, but ffprobe's bit rates, frame counts and durations come from walking the whole `idx1`/OpenDML index (`calculate_bitrate`, `clean_index`, `guess_ni_flag`). Matching it means porting about 1,000 lines of avidec.c for a legacy format; revisit if AVI turns out common in real libraries. |
| MPEG-TS / M2TS | ffprobe | No codec parameters at container level: every field comes from PES and bitstream parsing (P5.4), and durations from PTS at both ends. Revisit after P5.4. |
| ASF / WMA / WMV | ffprobe | Rare in current libraries. |

Shared with these readers: `Metadata` (AVDictionary order and case rules),
`ChapterList` (`avpriv_new_chapter`, `compute_chapters_end`),
`AttachedPicture` and `FormatTiming`'s bit-rate fallback
(`estimate_timings_from_bit_rate`). When a reader meets something it does
not handle, it returns `Unsupported` rather than guess, so the caller uses
ffprobe for that file.

## Amendment (P35, 2026-12-27): the ffprobe fallback

Until now nothing ran ffprobe: a file a reader returned `Unsupported` for
(DTS beyond the core, MPEG-TS, AVI, ASF, compressed ID3v2 frames,
chained Ogg and the rest above) kept no streams, run time or chapters.
A library scan now probes such a file with jellyfin-ffmpeg's ffprobe,
the program beside the ffmpeg found at startup (`FfmpegBinary`), run
as Jellyfin runs it (`-analyzeduration 200M -probesize 1G -i file:...
-print_format json -show_streams -show_chapters -show_format`, without
`-show_frames`), confined like ffmpeg's background work (background
priority, the media's folder read-only, no network), killed after 60 s
or 64 MiB of answer. The answer deserializes into `ProbeResult`
(`ProbeResult::from_ffprobe_json`, foxden-probe), so the normalizer is
the same for both sources.

Layers: the JSON reading stays in foxden-probe (L1, beside the type it
fills, no I/O); the runner is in foxden-media (`FfprobeRunner`, L3), with
every other ffmpeg child; foxden-library (L3, before foxden-media) gets
it as a `FallbackProbe` the server passes in, as it does the `ProbeHook`.

An ffprobe answer has no raw tags (a track's tags come from ffprobe's
`format.tags`, as Jellyfin's do when ATL fails), no picture bytes, no peak
bit rate and no keyframes (HLS falls back to equal segments), and the
probe hook (subtitle extraction, which demuxes natively) does not run
on it. Without a usable ffprobe such files keep no facts, as before: one
startup warning when ffprobe does not run, and the per-file warning.
