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

- A cookie (`jf-syncplay`, the group id) puts the SyncPlay island in the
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

## Consequences

Two headless browsers on one server stay within 20 ms, and a seek or a
pause reaches both. The music player does not join groups. Jellyfin's
apps (and Jellyfin Desktop, P21.4) keep jellyfin-web's own client.
