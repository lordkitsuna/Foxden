# 0037. Home screen settings

## Context

P15.11b lets users choose and order the home page's sections, as
jellyfin-web does with ten "home screen section" menus, and adds a
setting of ours: Continue Watching and Next Up as one row.

## Decision

- The sections are kept exactly where jellyfin-web keeps them:
  `homesection0` to `homesection9` in the `CustomPrefs` of the
  `usersettings` display preferences for the client `emby`, read with
  jellyfin-web's defaults and rules (`getAllSectionsToShow`), so both
  clients show the same home. The server already stores them (`HomeSections`).
- Our merged row is `rsmergeresumenextup` in the same `CustomPrefs`; the
  `rs` prefix keeps it apart from jellyfin-web's keys (ADR 0005), which
  ignore it. It applies when both sections are shown, at the place of
  the first: items under way first, in Continue Watching's order, then
  Next Up's episodes of series not already in the row. Next Up answers
  carry no date to interleave the two by without more queries.
- The settings are a page of their own (`/web/settings/home`, where
  P15.12's settings will join it): one list of every section, ticked
  when shown, in the order stored, reordered by dragging or arrow
  buttons (a lazy island), posted as a plain form. The home page itself
  loads no script for it.

## Consequences

jellyfin-web and our client stay in step. Live TV and active recordings
can be chosen and are stored, but our home page does not show them yet.

## Notes

- P15.12c1 keeps the playback and subtitle settings where jellyfin-web
  keeps them (user configuration; `usersettings` `CustomPrefs`). One
  exception: the server keeps `enableNextVideoInfoOverlay` as a typed
  value and answers it as C# prints booleans ("False", also before it
  was ever set), which jellyfin-web's `toBoolean` cannot read (it falls
  back to "on" and relies on its per-browser copy). We write it as
  jellyfin-web does and keep our own copy in
  `rsenablenextvideoinfooverlay`, read first.
- P15.12c2 adds the settings jellyfin-web keeps in the browser, under
  its keys: streaming limits (`maxbitrate-{Video|Audio}-{in network}`
  with `enableautobitratebitrate-...`; home network or not as
  `GET /System/Endpoint` says, asked only when a fixed limit is
  chosen), `subtitleburnin`, `alwaysBurnInSubtitleWhenTranscoding`, the
  display language (`{user id}-language`, also our `foxden_language`
  cookie, since our pages are rendered on the server), and our own
  subtitle size (`foxden-subtitle-size`). A lazy island (`LocalSettings`,
  about 5 KB) shows and stores them; changes apply at once, without the
  pages' Save button. "Auto" keeps the device profile's limit: we run no
  bitrate test. The quality fields show whatever the user's transcoding
  policy (jellyfin-web hides them without it).

