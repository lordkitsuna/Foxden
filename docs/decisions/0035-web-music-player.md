# 0035. Web music player: one island in the shell, the queue in the browser

## Context

P15.10 gives the web client music playback designed for listening
rather than borrowed from the video player: a mini player that stays
while the user browses, a Now Playing view with the queue, gapless
playback, endless play and system media controls. The video player
(ADR 0034) lives on its item's page and moves into the dock when the
page is left (ADR 0033); music is the other way round: playback outlives
every page, and pages only feed it. jellyfin-web keeps its queue in
memory (`playqueuemanager.js`), so a reload loses it, and asks
`PlaybackInfo` for each track it plays.

## Decision

- One island, `MusicPlayer`, rendered by the shell in a slot of its own
  (`#music-bar`) outside `<main>`. `navigation.js` swaps `<main>` only,
  so the island and its `<audio>` element survive every in-client
  navigation without being moved. When the current page has no player
  yet and the next one has, the script adopts the new page's slot and
  hydrates it.
- The shell renders the island on music pages (albums, artists,
  playlists, tracks), and on every page while the browser has a queue
  (a `foxden-music` cookie the island sets and clears), so pages without
  music load no WASM and a reload anywhere restores the player.
- The queue is kept in the browser's local storage, per user
  (`foxden-music-queue-{userId}`): entries with the item id and what the bar
  shows (name, artists, album, cover, length), the current index and
  position. A reload restores it paused. Pages give the island what to
  queue with their buttons: a "Play" button carries its entries as JSON
  in a data attribute, built by the server from the items it already
  has, so the island asks the API for nothing to fill the queue; a
  delegated click listener on the document reads it.
- Each track is played as the video player plays an item: `PlaybackInfo`
  with the browser's device profile (its audio part, P15.9a), then
  `Audio/{id}/stream.{container}?Static=true` for direct play or the
  answer's transcoding URL. Reports as jellyfin-web sends them: start,
  progress every 10 s and on pause, stop; each track is its own play
  session.
- Gapless playback (P15.10d) preloads the next track on a second
  `<audio>` element and starts it when the first ends; crossfade ramps
  the two elements' volumes. Web Audio scheduling, which would make the
  join sample-exact, is not used: it would decode whole tracks in memory.
- Desktop apps (P15.10e): their mpv plays audio too (`streamdata.type:
  "music"`); the queue, bar and reports stay ours, as for video.

## Consequences

Music keeps playing while the user browses and survives a reload, and
the WASM is loaded only once music is involved. The queue is per
browser, not per account (jellyfin-web's is per tab). Pages must build
the entries for their buttons, which ties the bar's fields to what the
pages already fetch.

## Notes

- P15.10a: `music_player` (the island and its bar), `music_playback`
  (`MusicPlayback`: queue, element, reports), `music_queue` (entries,
  local storage, the cookie under `{base}web`), `music_entries` (the
  server's JSON for buttons). Albums' "Play" carries their tracks, a
  track's itself, an artist's their songs by year, album, disc and
  number (at most 300); track rows play the album from their index (the
  album's entries are on the list once, `data-music-queue`). A restored
  queue loads nothing until "Play". Checked in headless Chrome: play,
  next, a row, the same element playing on after an in-client navigation,
  a reload restoring the bar paused where it was and resuming there, and
  a fresh browser adopting the slot from the album page. WASM after
  P15.10a: 524 KB (219 KB gzip), 54 KB more.
- P15.10b: the Now Playing view (`music_now_playing`) opens over the page
  above the bar, which stays as its controls: cover, track, artists,
  album, shuffle and repeat (off, all, one), the queue (drag to reorder,
  click to play, remove) and the history (the last 50 tracks started).
  Shuffling reorders what follows the current track and keeps the order
  to put back; repeat and the history survive a new list. "Play next"
  and "Add to play queue" are in "⋯" menus (popovers anchored to their
  button) beside "Play" and on each track row (a row queues its own
  track); playlists (folder pages) get "Play" with their items. The
  queue and history lists are plain DOM written when the queue changes,
  with one listener per event on each list: Leptos views per row, and
  the controls passed into the view as children (type-erased views),
  cost 33 KB more than this. WASM after P15.10b: 563 KB (235 KB gzip),
  39 KB more.
- P15.10c: Jellyfin 10.11.11 keeps no release type (nothing reads
  MusicBrainz's `RELEASETYPE` tag), so an artist's albums are grouped
  from what it has (`music_rows::AlbumGroup`): album artist "Various
  Artists" is a compilation; at most six tracks (`ChildCount`) lasting
  under 30 minutes is a single or EP (the length is the album's run time
  from its children, P15.8e); the rest are albums; "Appears on" stays
  the albums it contributes to. jellyfin-web has no top tracks: ours are
  the user's five most played of the artist's songs, else the first five
  by year, album, disc and number. Both lists, and the music library's
  new Songs tab, are a `song_table::SongTable` (title, artists, album,
  length, plays, date added; on the library page the headers are sort
  links: the current column reverses, plays and dates sort highest
  first). Strings jellyfin-web lacks ("Top tracks", "Singles and EPs",
  "Compilations") are our own English strings (`strings/own/`, keys
  `Rs...`), which other languages fall back from. No island code: the
  WASM stays at 563 KB.
- P15.10d: `music_deck` holds the two `<audio>` elements; their events
  carry which element sent them, and only the playing one's count. Within
  15 s of the end (more with crossfade) the next track's `PlaybackInfo`
  is asked and its stream loaded on the standby element; on `ended` it
  plays and the elements swap roles. Measured in headless Chrome on the
  demo's FLAC tracks: 9-15 ms from the old track's `ended` to the new
  one's `playing`, the new one starting at 0.000 s. Crossfade (off, 3 s,
  6 s, a chip in the Now Playing view, kept in the browser) starts the
  next track that many seconds before the end and ramps the volumes on
  each `timeupdate` (4 steps a second); the old track ending finishes the
  ramp at full volume. Endless play: when the queue runs out with repeat
  off, an Instant Mix of the current track (`/Items/{id}/InstantMix`,
  50 tracks, those queued left out; `instant_mix`) is appended near the
  end, so its first track is preloaded like any other (jellyfin-web has
  no endless play; it only offers "Instant mix" as a command). System
  media controls (`media_session`, through `Reflect`: web-sys keeps the
  Media Session API behind its unstable flag): title, artists, album,
  cover, playing state, position, and play, pause, previous, next and
  seek actions. WASM after P15.10d: 583 KB (244 KB gzip), 20 KB more.
- P15.10e: in a desktop app (P15.9f's `native_player`), each track is
  asked for with the app's device profile and loaded in its mpv
  (`streamdata.type: "music"`, one track at a time); the bar's controls
  call mpv, its events drive the bar, the reports, the media session, the
  queue's advance (`finished`) and endless play. The browser deck stays
  unused, so gapless playback and crossfade are the browser's only;
  leaving the page stops mpv (the queue resumes after the reload).
  Tested by emulation only (`cargo xtask web-check native-music`,
  `crates/foxden-web/checks/native-music.mjs`: a fake shell recording
  the calls). `base_url::absolute` is now shared by mpv,
  the video player and the media session. WASM after P15.10e: 587 KB
  (245 KB gzip).
- P15.10f: `MusicPlayer` is a lazy island too: pages with the bar or a
  queue (an album, an artist, any page while the `foxden-music` cookie is
  set) fetch the shared chunk and the music player's (413 KB in all,
  183 KB gzip) after the main module; navigation.js's adoption of
  `#music-bar` is unchanged (the island is hydrated once, by either
  loader). Sizes in ADR 0034's P15.10f note.

Revised 2026-12-18: the bar has a close button (not while it plays a
SyncPlay group's queue, which the group's own bar leaves). Closing
stops the track (its stop report sent), empties the queue kept in the
browser and clears the `foxden-music` cookie, so the bar stays away
after a reload until something plays again; the system's media
controls let go too. Before, a queue once started was kept for good.
