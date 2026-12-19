# 0071. A trickplay folder of the server's choosing

## Context

Trickplay sheets add up to gigabytes. Jellyfin keeps them in its data
folder, or beside each video when a library saves them with the media.
Under the process lock (ADR 0070) the media folders are read-only, so
only the data folder is left, which may sit on a small disk. The user
asked on 2026-12-18 for a folder the server manages, chosen in the
settings, whose sets stay tied to their videos.

## Decision

- `TrickplayPath` in our own `storage.toml` (Jellyfin has no such
  setting) names the folder: an absolute path, or empty for
  `<data>/trickplay`. It is set on the dashboard's Storage page
  (`/foxden/System/Storage`), which refuses relative paths and folders
  overlapping a library's media folders. Below it Jellyfin's layout stays
  (`<first two characters of the id>/<id>/<width> - <W>x<H>/`); the
  database ties each set to its video as before (`TrickplayStore`).
- The setting is read at start, like the other folders the lock makes
  writable: a change takes effect at the next start, which makes the
  folder and adds it, and the previous one, to the lock.
- The folder in use is recorded (`<data>/trickplay-root`). When the
  setting names another, the sets move there in the background after
  start: each item's folder renamed on the same file system, else its
  files cloned (`FICLONE`, a reflink) where the file system can, else
  copied (`foxden_os::folder_move`), one item at a time under the
  trickplay turn. Until a set has moved it is served and refreshed
  where it is. A stopped move goes on at the next start; the record
  changes when all have moved.
- Backups put the sets under `Trickplay/` when the Trickplay option is
  chosen (never under `Data/`); a restore puts them into the folder in
  use, also those an older backup has under `Data/trickplay`.
- The importer copies Jellyfin's sets into the folder in use.

## Consequences

Sheets can live on any disk the server may write to, outside the
*arr manager's folders, without regenerating them. A folder that
cannot be made leaves the sets where they are, with a warning. Only
item folders in the layout are moved; anything else in the old folder
stays.
