# 0067. LRCLIB lyrics, opt-in per library

## Context

Jellyfin 10.11 has no lyrics provider of its own: remote lyrics search
answers an empty list until a plugin adds one, in practice the official
LRCLIB plugin (lrclib.net, an open lyrics database needing no key). ADR
0060 keeps remote metadata providers out; lyrics are not metadata
matching (nothing is identified or overwritten), and the user decided
on 2026-12-14 to have LRCLIB built in, opt-in.

## Decision

- LRCLIB is the one lyrics provider, named as the plugin names it
  (`LrcLib Lyrics`), with Jellyfin's remote ids
  (`<GetMD5 of the lowercased name>_<LRCLIB id>_<synced|plain>`).
- It is off unless a music library enables it: `DisabledLyricFetchers`
  lists it by default (library options without the list take that
  default; migration 0038 adds it to stored lists), and
  `/Libraries/AvailableOptions` offers it with `DefaultEnabled: false`.
  jellyfin-web's "Lyric downloaders" checkbox and foxden-web's library page
  enable it.
- A search from the lyrics editor uses `/api/search` (track, all
  artists, album), synced results first, and only for tracks of a
  library that enabled it (Jellyfin asks every provider whatever the
  library says). Previews and downloads take the id a search gave.
- The plugin's exact lookup (`/api/get` with length) is for the
  scheduled "Download missing lyrics" task (P22d2), over enabled
  libraries only. A track LRCLIB lacked is not asked about again for
  30 days (Jellyfin asks daily), and one whose lyrics the user deleted
  not at all.
- Requests go one at a time, 200 ms apart, a 429 retried once after
  `Retry-After`, as LRCLIB asks; the user agent names this server.
- Downloads are saved like uploads (ADR 0023: the metadata folder).

## Consequences

Nothing leaves the server for LRCLIB until an administrator ticks the
box for a library; then a track's title, artists, album and length go
to lrclib.net when lyrics are looked up.
