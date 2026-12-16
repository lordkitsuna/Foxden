# 0065. SyncPlay in the web client: a shell island and speed correction

## Context

Our web client renders pages on the server and swaps `<main>` on
navigation (ADR 0033). A SyncPlay member must keep its WebSocket and its
group across page swaps, open each new queue entry's page, and drive
whichever video player is showing. The server (ADR 0064) starts a member
that caught up when the group reaches it. A start that is late, but
within the tolerance, still leaves the member a few hundred milliseconds
off (310 to 420 ms in the first browser checks). jellyfin-web's own
correction is off by default.

## Decision

- A cookie (`foxden-syncplay`, the group id) puts the SyncPlay island in the
  shell on every page, the way the music bar's cookie does (ADR 0035).
  The island holds the WebSocket and measures the server's clock with
  `GetUtcTime`. Once its socket is open it joins the named group, which
  the server answers for a member already in the group by telling only
  it the group again. It reads the group's messages and shows the group
  and its notices.
- Create, join and leave are plain forms on `/web/syncplay`, and
  "Watch together" is a plain form on an item's page. They call the API
  as the browser's session and set or clear the cookie. No script runs
  until the island does the joining.
- The island and the video player find each other through a link in
  the WASM module (`sync_play_link`). The player attaches while it plays
  a group's entry. The island hands it steps and reads its media
  element. A new entry without a player opens its page with
  `data-autoplay`, and that page's player starts the entry paused at the
  group's position, then reports ready.
- In a group, the player sends play, pause and seek to the group, does
  not skip segments by itself, and asks for the next entry at the end.
- The player keeps the anchor of the last start (the group's position at
  a moment). While it plays, it changes its speed by up to 8 % when it
  is more than 50 ms off, until it is within 20 ms. More than 2 s off,
  it asks the server for a catch-up. The server's late start carries the
  group's position, not the member's, so the player closes the gap.
- A group whose members are all disconnected is not listed (it still
  waits for them).
- Listening together (P21.6): albums, songs and artists offer "Listen
  together", which makes their tracks the group's queue (as their pages'
  "Play"). While in a group the shell always has the music player. A new
  entry that no video player takes goes to the music player first. It
  looks the item up and plays it if it is a track, otherwise it opens
  the item's page. While the music player follows the group, it shows
  the group's queue (tracks looked up once each). The browser's own
  queue stays stored and comes back when the browser leaves. The bar's
  controls, its queue view and the pages' play and queue buttons become
  group requests. A track's end asks for the next one. Crossfade,
  preloading and endless play are off, so each change of track waits
  for everyone to be ready. In the checks this took about a second.
- Jellyfin Desktop (P21.4): the app shows our web client and plays
  through its mpv (ADR 0034), so the group's steps drive mpv as they
  drive an element. `GroupFollow` works on a `GroupMedia` (an element,
  or the video or music player's mpv). The app's player source
  (`PlayerComponent.cpp`, read 2026-12-12) gives what this needs. A load
  with `autoplay: false` opens paused (`pause=yes`). `positionUpdate`
  comes when the position moved 100 ms or more. `seekTo` is exact but
  sends nothing when it is done. `buffering(percent)` comes while it
  waits unpaused. `setPlaybackRate` is in thousandths. So with mpv,
  ready is the position reaching a seek's or load's target (within
  0.5 s), or its `paused` signal after the load, or a 2 s timeout. The
  drift is measured at each position update, and buffering is reported
  from `buffering`. Over mpv's picture the page is hidden, apart from
  the SyncPlay pill.
- A queue update that moves to an entry (`NextItem`, `PreviousItem`,
  `SetCurrentItem`, `NewPlaylist`) starts it, even when it is the same
  entry (repeat one), as jellyfin-web does.

## Consequences

Tested with an emulated mpv (a fake `window.api.player` that behaves as
the source describes) beside a browser, the members stay 20 to 60 ms
apart through pauses, seeks, track changes and leaving. The rest is
between Chrome's video clock and the fake's. Not yet tried in the real
app.

Two headless browsers on one server stay within 20 ms, and a seek or a
pause reaches both. The same holds for music, and after a skip or a
track's end the two are within 10 ms. Tracks are not gapless in a group.
A desktop app's mpv does not follow a music group. Playlists have no
"Listen together" yet, because their pages have no music "Play".
Jellyfin's apps (and Jellyfin Desktop, P21.4) keep jellyfin-web's own
client.

## Amendment (2026-12-13): the room

A group's entries used to open on the item's page, whose player then
filled the window: the group's queue and links were on another page. A
member now watches in a room (`/web/syncplay/room/{id}`, where "Watch
together" leads and the bar opens each new entry): the player stays in
the page at a theatre size, with the group (members, Leave, guest links)
beside it and the queue below. The queue is an island (`SyncPlayRoom`)
fed by the bar through `sync_play_link`, as the music player is; it
plays, moves and removes entries and sets shuffle and repeat, with the
SyncPlay requests the music bar already sends. The guest link forms
there replace only their part of the page (`data-part`), so the playing
video is not touched. A desktop app's mpv still fills the window, as it
draws over it. Guests watch in the same room on their item page
(`/web/guest/item/{id}`), with the queue to read only (the server lets
them play, pause and seek at most) and Leave to the guest farewell.
