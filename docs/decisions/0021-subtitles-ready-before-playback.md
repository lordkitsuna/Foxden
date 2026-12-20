# 0021. Embedded subtitles are ready before playback starts

## Context

Jellyfin 10.11 extracts a file's embedded subtitles only when a client
first asks for one: `SubtitleEncoder.GetReadableFile` runs
`ExtractAllExtractableSubtitles`, an ffmpeg pass over the whole file that
writes every text track to the subtitle cache. On a large remux that
takes seconds to minutes. Clients start the video meanwhile (the web
client fetches external subtitles separately from the video and does not
wait for them), so the opening dialogue plays without subtitles. Sidecar
files (`.srt` and the like) are only converted and arrive quickly. The
user asked on 2026-12-06 for a fix that does not burn the subtitles in.

## Decision

- Text subtitle tracks embedded in Matroska and MP4 files are extracted
  during the library scan's probe, natively: the Matroska pass that
  already walks every cluster for the peak bitrate also reads the blocks
  of text subtitle tracks (other blocks are skipped by size); MP4 text
  samples are read through the sample table. Each track is cached under
  the item's subtitle cache, keyed to the file's size and modification
  time, in the form Jellyfin's cache would hold it.
- When `PlaybackInfo` returns a source whose embedded subtitles are not
  cached (a file changed since its probe, an image track), extraction
  starts in the background right away instead of on the client's first
  subtitle request. A subtitle request that arrives meanwhile waits for
  that same extraction.
- Image subtitles (PGS, DVD, DVB) are extracted only at that point, not
  during scans, since a track can be tens of megabytes.
- Our web client (Phase 15) holds the first frame until the selected
  external subtitle track has loaded (and, for ASS, its renderer and
  fonts), with a timeout so a broken track never blocks playback.

## Consequences

Subtitle requests answer from the cache, so third-party clients get the
subtitles before the opening lines without any change on their side;
the responses keep Jellyfin's shape. Extraction reads a Matroska file
nearly in full (see the P28.1 note), not "a little more" of it and the cache grows by the text tracks (usually tens of
KB each). Clients that read subtitles from the stream themselves (Kodi,
mpv-based players) were never affected and see no change.

## Notes

- P11.5b3: the scan's probe runs the server's probe hook
  (`foxden_library::build::ProbeHook`, since foxden-library cannot depend on
  foxden-media) on each new or changed file, which fills
  `foxden_media::subtitles::SubtitleCache`. Extraction is a second pass over
  the file rather than part of the peak-bitrate walk: the demuxers skip
  unselected streams after reading each block's track number (Matroska)
  or leave their samples out (MP4), so the pass reads the block headers
  the walk would have to read anyway, while the bitrate walk (foxden-probe)
  stays free of subtitle writers (foxden-media).
- The record is `source.txt` in the item's cache folder: the source's
  size and modification time (nanoseconds) as the file system gives them
  at extraction, written after the tracks; tracks are written through a
  temporary file and renamed. A missing or different record means stale.
- Files probed before P11.5b3 are not reprobed for this; P11.5d's
  extraction when `PlaybackInfo` answers fills their caches.
- P11.5d: `PlaybackInfo` starts `SubtitleExtractions::prepare` for the
  sources it returns: every embedded or `.mks` cache that is missing,
  stale or lacks the image tracks the source has is extracted in the
  background, one extraction per cache, which a subtitle request waits
  for. PGS is copied natively to `.sup`; DVD and DVB subtitles are not
  extracted (Jellyfin's `IsExtractableSubtitleStream` is text or PGS
  only). The cache record notes whether image tracks were included, so a
  scan's text-only extraction does not count as one with them.
- P15.9d: our web client waits before its first `play()` until the
  selected WebVTT track has loaded or failed, at most 4 s
  (`foxden_web::subtitles`, ADR 0034 notes). ASS is burned in by the server
  for now, so there is no renderer or font loading to wait for.
- P28.1 (2026-12-17, user decision): the scan no longer extracts. Text
  subtitle blocks lie between the video's, so reading their headers
  reads the whole file from disk (Phase 27 measured a cold first scan of
  146 GB of episodes going from 108 s with the files cached to 313 s;
  a probe alone reads about 1% of a file). The probe hook now only
  queues files with text tracks (`SubtitleExtractions::queue_probed`),
  and one worker on the background runtime extracts them a file at a
  time after the scan (`run_queue`); the scan finishes without waiting,
  and a file played before its turn is extracted by `prepare` as
  before. The queue is in memory: files still queued when the server
  stops are extracted when first played.
- P28.2: extraction reads through the `Cues` when they point at every
  block of the selected tracks (`MatroskaDemuxer::read_through_cues`):
  only subtitle tracks, only files mkvmerge wrote (`WritingApp`
  "mkvmerge ..." or its `no_variable_data` mark), every cue with
  `CueRelativePosition`. mkvmerge cues every keyframe and every subtitle
  block is one, so the cues list them all; other muxers may cue only
  some, and a missed block would be a missing line, so their files are
  walked. On real episodes: 7-9 MB read instead of about 1.3 GB, the
  same packets as the walk; old mkvmerge (2010) did not cue subtitles.
- 2026-12-20: a walk read each block's header with a separate small read
  (`EbmlReader::read_at` seeked absolutely, which empties a `BufReader`),
  so a hard disk saw thousands of scattered requests per gigabyte: a
  tester's drive showed high load and about 1 MB/s while a film was
  first played. `read_at` now seeks relatively, keeping the buffer, and
  the walk reads through a 4 MiB buffer: one sequential pass. On a
  565 MB test file, 25,901 reads became 281; it now reads the whole file
  from disk instead of about a tenth of it, which costs a local SSD about
  twice the time (1 s against 2 s there) and saves a hard disk or a
  network share far more. The cue path and MP4 keep small reads, since
  they jump from block to block.
