# 0019. Smarter playback decisions, with a safe retry

## Context

Jellyfin's `StreamBuilder` decides direct play, remux or transcode from
the device profile the client sends. Clients only see the outcome
(`PlaybackInfo`'s media source: URLs, container, `TranscodingUrl`,
`TranscodeReasons`), so the server may decide better without changing the
wire shape (ADR 0012). Device profiles are often wrong, which is why
Jellyfin is cautious; a bolder decision can pick direct play for a device
that then fails.

## Decision (user, 2026-12-05)

`StreamBuilder` is first ported faithfully (P10.2, tested against
Jellyfin's decisions); these improvements are layers on top, each with
tests showing where it departs from the port:

1. A compatible audio track instead of a transcode: when the client did
   not choose a track, the default becomes a track of the same language
   the device plays directly (e.g. AC3 next to TrueHD).
2. DTS core copy: a device that plays DTS but not DTS-HD gets the DTS core
   split off losslessly instead of a re-encode.
3. Audio-only work when the video fits: never a video transcode because
   of audio alone.
4. Bitrate limits checked against peak bitrate over a few seconds
   (measured at scan time by our probe), not the container average.
5. Dolby Vision profile 7 to 8.1 while remuxing (Phase 11), so most HDR
   devices play UHD remuxes without a video transcode.
6. Keyframe positions recorded at scan time: exact HLS playlists at once,
   fast start and seeking for remuxes (Phase 11).
7. Every decision records its reasons; the dashboard shows why a play was
   not direct.
8. Per-device overrides set by an administrator, relaxing or tightening
   what a device's profile claims (opt-in).

Safe retry: a decision that went further than the ported `StreamBuilder`
would (1, 4, 8 and any other relaxation) is remembered per device and
media characteristics. When the client then reports the failure (it asks
`PlaybackInfo` again for the same item with direct play or direct stream
turned off, or stops with `Failed` set, or stops near the start within
seconds), the retry gets the conservative decision, and that device is
not offered the bolder decision for files like it again (learned per
device, visible and resettable in the dashboard). The server cannot make
a client switch by itself; this covers clients that retry, which is how
Jellyfin's own fallback already works.

## Consequences

More direct play and fewer lossy transcodes; a small table of learned
device limits; each improvement must be tested both against the faithful
port and in its failure-and-retry path. Which clients report failures,
and how, is checked per client at M3.

## Notes

- P11.4d: audio-only HLS requests copy audio that fits the request
  (`CanStreamCopyAudio`) instead of re-encoding it; Jellyfin runs
  `TryStreamCopy` for video requests only, so it re-encodes even AAC to
  AAC when only the container is unsupported. The segments carry the
  same codec the playlist names, so a client that accepts the playlist
  accepts the segments.
- P12.3b1: layer 3 runs end to end. A transcode needed only for the
  audio copies the video through ffmpeg (HLS MPEG-TS and fMP4, HEVC
  tagged `hvc1`, and progressive streams) with the audio encoded
  (`tests/audio_only_transcodes.rs`).
- P12.3b2: with an ffmpeg that can drop dynamic HDR metadata, copies
  that need the removal are allowed as in Jellyfin (before, without
  ffmpeg, they were refused and the video encoded). The removal filters
  run on every copy that needs them, progressive MP4 and Matroska
  included, where Jellyfin applies none (a correction: the copy decision
  assumed the removal).
- ADR 0073: a `KnownClient` layer tightens the profiles of apps known to
  claim what they cannot play (the Samsung TV app and FLAC), before the
  other layers; it can be turned off per device like them.
- 2026-12-19 (user decision): layer 4 stands down when it changes
  nothing. Over the limit only by its peaks, a file became an HLS
  transcode whose video bit rate still fit the source's average, so
  `CanStreamCopyVideo` copied the video, peaks and all: a remux showing
  `ContainerBitrateExceedsLimit`. Such a decision is replaced by the
  average's (direct play, as Jellyfin), and the layer is not recorded.
  The peak counts only where the transcode lowers the video's bit rate.
- P35 (user decision, 2026-12-27): the safe retry learns from stored
  decisions, so a device's decisions are stored while `SafeRetry` is
  on even with `DecisionRecords` off (which then only keeps the
  dashboard list away). Before, the bolder layers stayed on with
  nothing ever learned, breaking the promise of one failed attempt.
