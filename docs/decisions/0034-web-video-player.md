# 0034. The web client's video player

## Context

P15.9 turns the prototype player (P15.3b: a `<video>` streaming the file
as is) into the client's real player. jellyfin-web asks the server how to
play an item (`POST /Items/{id}/PlaybackInfo` with a device profile built
from the browser's codec support, `scripts/browserDeviceProfile.js`),
plays the file directly when it can (`Videos/{id}/stream.{container}?
Static=true`), and otherwise the transcoding URL the answer names (HLS,
through hls.js where the browser has no native HLS). Its player is a
separate full-screen view with its own OSD; subtitles are WebVTT text
tracks or, for ASS/SSA, JASSUB (libass compiled to WebAssembly).

Constraints from earlier decisions: islands send and decode small
structs of their own, not `jf-model` DTOs (ADR 0032, the WASM size);
a started player survives navigation in the dock (ADR 0033); the first
frame waits for the selected external subtitle track (ADR 0021); the
server already decides boldly with a safe retry (ADR 0019) and serves
fMP4 and MPEG-TS HLS, remuxed natively where it can (P11).

## Decision

- One island, `VideoPlayer`, on the item's page. Until it is started it
  shows the item's backdrop with a play button and fetches nothing.
  Starting it (its button, the page's Play button) asks `PlaybackInfo`
  and plays; a "theatre" mode then fills the window over the shell with
  our OSD (P15.9c), and leaving the page docks it as before.
- The playback decision stays on the server. The island builds a device
  profile from what the browser says it can play
  (`HTMLMediaElement.canPlayType`, `MediaSource.isTypeSupported`), in the
  shape jellyfin-web sends for the same browser, as a small serializable
  struct; it reads only the fields it needs from the answer.
- Delivery: a source the browser can play directly or direct-stream is
  played from `stream.{container}?Static=true` as jellyfin-web does.
  Otherwise the HLS transcoding URL: natively where the browser has HLS
  (Safari, Chrome since it shipped native HLS, Android); elsewhere
  through our own Media Source Extensions loader in Rust (P15.9b), which
  asks the server for fMP4 segments so it never has to transmux MPEG-TS.
  No hls.js.
- Reports follow jellyfin-web: start, progress every 10 s and on pause,
  seek and track changes, stop (keep-alive) with
  `DELETE /Videos/ActiveEncodings` for transcodes; the play method,
  media source and stream indexes are the ones actually used.
- Subtitles (P15.9d): text tracks as WebVTT `<track>` elements the server
  converts; ASS/SSA through a renderer chosen in that step (JASSUB, MIT,
  as a lazily loaded asset, is the candidate; it needs its own ADR note
  for size and licence); image subtitles are burned in by the server.

## Consequences

The server stays the single place that decides how media is delivered,
and jf-web gains no new dependency for P15.9a. Browsers without native
HLS cannot play transcodes until P15.9b. The device profile code runs in
the WASM package, so its size is measured with each sub-step.

## Notes

- P15.9a (2026-12-08): headless Chrome 158 answers `maybe` for
  `application/x-mpegURL` and `video/x-matroska`, so Chrome plays both
  the demo's Matroska files directly and HLS transcodes natively
  (checked: a Matroska H.264 file plays from `stream.mkv?Static=true`;
  an HEVC file, which Chrome does not decode, plays from the server's
  `master.m3u8`, and leaving the page stops the transcode).
- WASM size: the package grew from about 160 KB to 222 KB after
  `wasm-opt` (95 KB gzip): the device profile's serializers, the
  `PlaybackInfo` answer's deserializers and the new player code (raw
  build +128 KB, gzip +36 KB). A size pass (hand-written JSON for the
  profile, fewer derived deserializers) is worth trying when the OSD
  lands (P15.9c).
- P15.9b: the MSE loader (`hls_loader`, `hls_playlist`, `fmp4_codecs`)
  reads the codecs from the init segment: the server's master playlist
  names the video codec only for copies (as Jellyfin's does). It fetches
  segments in order, at most 30 s ahead, keeps 20 s behind, and serves a
  seek by going on in order from the segment the playlist places there:
  a transcode restarted for a seek starts at the keyframe before it
  (`-ss -noaccurate_seek -copyts`, as Jellyfin), so that segment's media
  begins a few seconds early and the seek position is reached one
  segment later. Small holes between ranges are jumped. Failed fetches
  retry with a pause growing to 8 s. WASM: 261 KB (119 KB gzip).
