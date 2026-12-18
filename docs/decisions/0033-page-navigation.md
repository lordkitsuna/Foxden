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
  `<main id="content">` and a dock. A small script of our own
  (`assets/navigation.js`, about 4 KB, loaded as a module so it never
  delays the first paint) takes over clicks on links and GET forms below
  `web/`: it fetches the page (`X-JF-Navigation: 1`), swaps `<main>`, the
  title and the drawer (for the current entry) inside a view transition,
  and pushes the history entry. Anything else (other origins, assets,
  POST forms, failed fetches, non-HTML answers) is a normal navigation,
  so the client still works without it.
- A player island that has started moves into the dock before the swap
  (`moveBefore` where the browser has it, so the media element keeps
  playing) and moves back when its item's page opens again; the island
  keeps its state because the element is the same. New islands are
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
visit are unchanged; the swapper is an enhancement. The dock is the
place where P15.9's player and P15.10's mini player live. Leptos's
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
