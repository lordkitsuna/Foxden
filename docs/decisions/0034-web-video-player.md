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
structs of their own, not `foxden-model` DTOs (ADR 0032, the WASM size);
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
- Subtitles (P15.9d): text tracks as WebVTT the server converts, loaded
  by a hidden `<track>` and drawn by us; ASS/SSA and image subtitles are
  burned in by the server for now (see the P15.9d note).

## Consequences

The server stays the single place that decides how media is delivered,
and foxden-web gains no new dependency for P15.9a. Browsers without native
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
  Revised 2026-12-19: a network failure is still retried for as long as
  it lasts, but a segment the server answers with an error five times
  fails the playback: the error shows and the playback is reported
  stopped, as jellyfin-web stops on a fatal error. A tester's transcode
  failing on the server had the loader asking for its init segment
  every 8 s for as long as the island lived, and the dashboard showing
  it playing. Leaving the page (`foxden-leave`) also ends the loader:
  islands outlive their page, so `current()` held after it.
- P15.9c: the started player fills the window (a `theatre` class on its
  frame, set from Rust and removed by `navigation.js` when it docks, so
  the dock needs no message from the island) under our own OSD
  (`player_osd`); docked, the OSD keeps the seek bar and play/pause.
  An audio or subtitle choice re-asks `PlaybackInfo` with
  `AudioStreamIndex`/`SubtitleStreamIndex` and resumes at the position,
  except a subtitle delivered apart to one delivered apart, which swaps
  the `<track>` in place. The device profile carries jellyfin-web's
  `IsSecondaryAudio Equals false` condition when the browser cannot
  switch a file's audio tracks (no `audioTracks`, or Firefox): Chrome
  then gets a transcode for a second audio track; where it can (Safari),
  the file plays and the player enables that track.
- Size pass (P15.9c): 388 KB (167 KB gzip) after `wasm-opt -Oz`, from
  261 KB: the OSD is 78 KB of it (the seek bar 19.5 KB, the menus
  14 KB) and the player's state, keys and stream switching most of the
  rest. Measured and dropped: hand-written JSON for the device profile
  (all of the request's serializers are 2.7 KB, 0.9 KB gzip, so writing
  it by hand cannot win more); one type-erased OSD button (`Signal` and
  `Callback` props) instead of one view per button (2.7 KB larger);
  `opt-level = "s"` (19% larger than `"z"`). What would help is loading
  the player only on pages with one: Leptos 0.8 has `#[island(lazy)]`,
  which needs the wasm-split tooling in the build (not adopted yet).
- P15.9d: subtitles delivered apart are loaded by a hidden `<track>`
  (the browser fetches, parses and times the WebVTT) and drawn by us
  into a layer over the video (`subtitle_track`, `subtitles`): the
  browser's own safe HTML for each active cue, in a style of ours, sized
  from the frame's width and the viewer's text size (kept in the
  browser, as jellyfin-web keeps its subtitle appearance), raised above
  the controls while they show. An offset shifts the cues' times. The
  first frame waits until the track has loaded or failed, at most 4 s
  (ADR 0021): in the demo the track loads at about 1.05 s and playback
  starts at about 1.2 s.
- ASS/SSA decision (P15.9d): burned in by the server, as jellyfin-web
  does when its renderer is off. The device profile lists only WebVTT
  as External, and Jellyfin's `SupportsSubtitleConversionTo` refuses
  ASS to WebVTT, so `PlaybackInfo` answers ASS (and PGS, DVD, DVB) with
  `DeliveryMethod: Encode` and a transcode that draws them with libass:
  styles, positions and colours stay exact, at the cost of a video
  encode while they show. Weighed: our own ASS renderer in Rust (a large
  project: libass handles shaping, karaoke, transforms and embedded
  fonts); the server converting ASS to WebVTT (loses positioning and
  styling, and goes against Jellyfin's rule, which other clients rely
  on); JASSUB (libass in WebAssembly, MIT, a module several times our
  whole WASM, plus fonts; an npm package): no transcode, exact
  rendering. JASSUB is the upgrade path when the transcode cost matters;
  adding it is the user's call.
- P15.9d fixed the server's master playlist for transcodes: the
  `CODECS` field lacked the video codec (only copies had it), so Chrome's
  native HLS played transcodes without a picture (docs/pitfalls.md).
  WASM after P15.9d: 412 KB (178 KB gzip), the subtitle layer and its
  menu adding 24 KB.
- P15.9e: the page gives the player its media segments and, for an
  episode, the next one (`/Shows/{seriesId}/Episodes?adjacentTo=`), so
  the browser fetches neither. Per segment type the player offers a
  "Skip Intro" button, skips by itself (not when the viewer seeked back
  into the segment) or does nothing, as jellyfin-web: the choice is kept
  in the browser under its key (`{userId}-segmentTypeAction__{Type}`,
  intros and outros ask by default; P15.12's settings page writes it).
  "Up next" shows in the outro, or 30-40 s before the end of an episode
  of ten minutes or more, counts down to the end and then plays the next
  episode unless hidden; "Start now" plays it at once. The next episode
  opens through `navigation.js` with `data-autoplay`: the new page's
  `main` is marked and its island starts once hydrated (a click on its
  start button right after the swap could come before hydration). The
  old playback is stopped and its source removed first, so it is not
  docked; a docked episode that ends does not open the next one.
  WASM after P15.9e: 449 KB (191 KB gzip), 37 KB more.
- P15.9f, desktop apps (Jellyfin Media Player, Jellyfin Desktop): they
  load the server's `/web/` in a Qt web view and inject
  `window.NativeShell` (with `AppHost.getDeviceProfile()`) and
  `window.api` (`window.apiPromise` while the web channel opens), whose
  `player` object drives their mpv. Detection: `NativeShell` plus `api`
  or `apiPromise` (`native_player`). Then `PlaybackInfo` carries the
  app's own device profile as it gives it (`RequestProfile::Native`), and
  the plan goes to `api.player.load(absolute URL, {startMilliseconds,
  autoplay: true}, {type: "video", headers, metadata, media}, audio,
  subtitle)`: audio `#N` (the Nth audio track of the file, from 1) for
  a file, mpv's choice for a transcode; subtitle `#,{absolute URL}` for
  a file delivered apart, `#N` for an embedded one, empty for none. Our
  controls call `play`, `pause`, `seekTo(ms)`, `setVolume(0-100)`,
  `setMuted`, `setPlaybackRate(1000 = normal)` and `stop`; its signals
  (`playing`, `paused`, `positionUpdate(ms)`, `updateDuration(ms)`,
  `finished`, `error`) drive the OSD's state, the session reports (which
  read the player's position while the element plays nothing), skip
  segments and "Up next". A stream change asks `PlaybackInfo` again and
  loads anew. The theatre view, OSD, menus, skipping and "Up next" stay
  ours; mpv draws the picture under the page, so in the theatre view
  everything but the player frame is `visibility: hidden` and the page
  transparent (and without a dark `color-scheme`, which paints the
  canvas). Leaving the theatre view, the page (`pagehide`) or, through
  `navigation.js`'s `foxden-navigate` event, the content stops mpv: nothing
  could show it while browsing, so there is no dock for it. Without a
  shell nothing changes.
  The API is taken from the app's documentation for web developers (a
  copy in a fork's repository; the upstream file and `mpvVideoPlayer.js`
  could not be fetched without the user's approval): to be checked in
  the real app. Checked against the app's `PlayerComponent.cpp`
  (2026-12-12, P21.4). `load` is `stop` plus `queueMedia`. A missing or
  false `autoplay` opens paused. `startMilliseconds` goes to mpv with six
  significant digits, so it is coarser past 1000 s. `seekTo` is an exact
  seek. The app also signals `buffering(percent)`, which we now hear. Tested by emulation only: a fake shell injected into
  headless Chrome records the calls and plays back events
  (`cargo xtask web-check native-video`,
  `crates/foxden-web/checks/native-video.mjs`). WASM after P15.9f: 470 KB (199 KB gzip).
- ASS/SSA, the user's decision of 2026-12-08: JASSUB is too large. A
  renderer of our own is planned (P15.9g): ASS parsed and laid out
  in Rust, the text drawn by the browser on a Canvas 2D layer with its
  own shaping and the file's embedded fonts (FontFace API), loaded as a
  lazy chunk only when an ASS track plays. Estimated well under 100 KB of
  WASM (not measured yet); burn-in by the server stays the fallback.
- P15.10f: `VideoPlayer` is a lazy island (`#[island(lazy)]`): its code
  is split out of the main module by `wasm-split-cli` in `cargo xtask
  web-build` and fetched only on pages that show the player (with the
  chunk it shares with the music player). Release sizes: main module
  162 KB (69 KB gzip), shared chunk 130 KB (64 KB), video player 205 KB
  (83 KB), music player 121 KB (51 KB); a page without a player loads
  162 KB instead of 587 KB, a video page 497 KB (215 KB gzip). The split
  costs 31 KB in all (618 KB, 266 KB gzip). The ASS renderer (P15.9g)
  will be a lazy function of its own.
- P15.9g: ASS/SSA are drawn by our own renderer, a WASM chunk loaded
  with the first ASS track (ADR 0036); burn-in stays the fallback (the
  viewer's `subtitleburnin` setting, or the renderer failing).
- P15.11c, keys (`player_keys`, jellyfin-web 10.11.11's video OSD keys
  unless marked ours), in the theatre view, never with Ctrl, Alt or
  Meta, while typing in a field or while a popover is open (Escape then
  closes it): Space and K play or pause; ← and J go back 10 s, → and L
  forward 30 s (jellyfin-web's skip lengths; the OSD's buttons now
  match); ↑ and ↓ change the volume by 2%; 0-9 jump to 0-90%, Home and
  End to the start and end; Page Up and Page Down go to the next and the
  previous chapter (the start of this one after its first 3 s); `<` and
  `>` step through 0.5-2× (jellyfin-web's rates, the speed menu's too);
  G and H move the subtitles earlier and later; F fullscreen; M mute;
  Shift+N the next episode; Escape closes the menu or leaves the theatre
  view. Ours: `,` and `.` step a frame back or ahead while paused (1/24 s:
  the frame rate is not known), C cycles the subtitle tracks and off, A
  the audio tracks. On every page (`navigation.js`): `?` lists the keys
  (`KeyHelp`, also in the user menu) and the keyboard's home-page key
  opens the home page; `/` and S open the search page (P15.12a) or
  focus its field, the keyboard's search key opens it too.

