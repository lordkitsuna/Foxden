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
the responses keep Jellyfin's shape. Scans read a little more of each
Matroska file and the cache grows by the text tracks (usually tens of
KB each). Clients that read subtitles from the stream themselves (Kodi,
mpv-based players) were never affected and see no change.
