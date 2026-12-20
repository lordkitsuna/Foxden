# 0033. Page navigation and offline: our own page swapper and a service worker

## Context

ADR 0007 asked for navigation that keeps islands such as the player
alive. Leptos 0.8.23 ships an "islands router" (`HydrationScripts
islands_router`, `islands_routing.js`): it fetches the next page with an
`Islands-Router` header and walks both documents node by node, using
branch marker comments (`mark_branches`) to replace what differs and
skipping islands. It assumes Leptos's own router and server integration
(which set `IslandsRouterNavigation` and the markers), does not know a
base URL (a `TODO` in its source), reads a global `event` in its form
handler, and keeps an island only if the next page has one in the same
place: a player on an item page would still be dropped when the user
opens a library.

## Decision

- Our pages share one shell (ADR 0032, P15.4b): top bar, drawer,
  `<main id="content">` and a hidden slot for a player (below). A small script of our own
  (`assets/navigation.js`, about 4 KB, loaded as a module so it never
  delays the first paint) takes over clicks on links and GET forms below
  `web/`: it fetches the page (`X-JF-Navigation: 1`), swaps `<main>`, the
  title and the drawer (for the current entry) inside a view transition,
  and pushes the history entry. Anything else (other origins, assets,
  POST forms marked `data-reload`, failed fetches, non-HTML answers) is
  a normal navigation (POST forms: revised below),
  so the client still works without it.
- A player island that has started keeps playing only through a
  refresh of its own page (a mark sent in place): it waits in the
  shell's hidden slot during the swap (`moveBefore` where the browser
  has it, so the media element keeps playing) and takes the new page's
  player's place; the island keeps its state because the element is
  the same. Leaving the page for another stops it (revised below). New islands are
  hydrated with Leptos's `__hydrateIsland`; when the first page had no
  islands, the new page's island loader is run first.
- A service worker (`web/sw.js`, versioned by the assets' hashes,
  `Service-Worker-Allowed` set to the base URL so it may cache images
  outside `/web/`): content-hashed assets cache first; the WASM package
  network first; images with a `tag` cache first (400 kept); pages
  network first with the 30 latest kept for offline use, dropped when
  the user signs out. The API and video streams are never cached.

- Live refresh (P15.6d): a page with a `data-live-socket` element (the
  home page) makes the script open the server's WebSocket
  (`socket?api_key=&deviceId=`, as jellyfin-web does; the token is in
  the page for this, as in the player's stream address), answer
  `ForceKeepAlive` with `KeepAlive` at half the interval, and refresh the
  page in place 2 s after `UserDataChanged` or `LibraryChanged` (not
  while the tab is hidden). The socket closes when the user leaves the
  page.

## Consequences

Pages stay full HTML documents, so reloads, bookmarks and the first
visit are unchanged; the swapper is an enhancement. Leptos's
islands router stays unused (no `islands-router` feature).

Revised 2026-12-17: touch devices (`(hover: none) and (pointer: coarse)`)
get no dock. On a phone the small window over the page was hard to use
and its bar (open, close) could end up under the music bar; leaving a
video's page there pauses the video instead (its progress is reported).
Elsewhere the bar sits above the docked video, clear of the music bar.

Revised 2026-12-17: one player at a time. The page script's `play`
listener, which already stopped theme media when other media played,
pauses whatever else plays: a video starting pauses the music bar, music
starting pauses a video in the page or the dock. The players follow
their elements' pause events, so their controls and reports keep up.

Revised 2026-12-18: no dock at all. On a media server, leaving the
video's page usually means not watching that episode now, so the small
window kept playing what the viewer had left. Leaving the page stops the
video wherever it plays: the player pauses, reports playback stopped
with its position (the resume point; a transcode ends) and goes with the
page (`foxden-leave`). Only a refresh of the same page (a played or
favourite mark sent in place) keeps it playing, through the hidden slot.
Since 2026-12-19 this holds for a player that has not shown a frame
too (still loading, or failing to): it had been left out, so a transcode
that never started stayed playing on the dashboard.

Revised 2026-12-19: POST forms are sent by the script too. Adding a user
reloaded the page and stopped the music bar, and so did every settings
form not marked `data-in-place`. Every POST form below `web/` is now sent
with `fetch`: files go as multipart, the rest URL-encoded. When the
answer is the page the form was on (saved settings), it replaces that
page where it stands. Otherwise (a new user's page) it is navigated to.
The swap also refreshes the top bar's user picture and menu. Forms marked
`data-reload` load normally because they sign in or out, send the
browser to another site, change the shell (SyncPlay, a guest joining) or
restart the server (a backup restore). An answer that is not HTML is
still loaded by the browser.
