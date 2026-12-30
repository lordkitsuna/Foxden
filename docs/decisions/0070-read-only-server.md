# 0070. The server runs read-only outside its own folders

## Context

Media folders belong to the *arr manager (docs/architecture.md section 1): the server
reads them and keeps everything it makes in its own folders (ADR 0018
for images, ADR 0023 for subtitles). Nothing enforced that, though: a
bug, or an exploited parser of a hostile file, could change or delete
the media, or start a program it dropped somewhere. ffmpeg already runs
in a Landlock sandbox (P26.4); the user asked on 2026-12-17 whether the
server could be locked too, without having to know the libraries'
paths in advance.

## Decision

- At the top of `main`, before any thread starts, the process puts
  itself under Landlock (`foxden_os::ProcessLock`, set up in
  foxden-server's `server_lock`). The ruleset handles only the write
  rights (write, truncate, create, remove, rename and link, device
  ioctls) and executing. Reading is not handled, so it stays open:
  libraries added later need nothing.
- Writes are allowed below the data, configuration, cache and log
  folders, `TranscodingTempPath` when set (not `MetadataPath`, which
  nothing writes to: metadata always goes to `<data>/metadata`; it was
  in the set until the audit of 2026-12-23), the
  trickplay folder (ADR 0071, and the previous one while sets move
  out), the Unix socket's folder, the temporary folder and `/dev` (the
  GPU). Programs may start from the system's folders (`/usr`, `/bin`,
  `/lib*`, `/opt`, `/nix/store`), ffmpeg's folder (`--ffmpeg`,
  `EncoderAppPath`, `$PATH`) and the server's own.
- The rule holds in the server's own code, lock or no lock (decided
  2026-12-25, after the audit of that day found it still depended on
  `process_lock::is_active`); the lock is the defence in depth below it.
  Without Landlock (an old kernel, `FOXDEN_SANDBOX=off`, not Linux) only
  that second guard is lost.
- Deleting media from a client is refused softly, as for a user
  without deletion rights: `CanDelete` is false for every item but
  collections and playlists (kept in the data folder), for every user,
  so clients hide "Delete"; a `DELETE /Items` answers Jellyfin's 401.
  The code that deleted media files, their folders, sidecars and other
  versions is gone: deleting a collection or a playlist removes only
  its own file or folder, strictly inside the internal data folder and
  apart from every library folder (compared with links resolved;
  `item_deletion::own_path`). A collection is deleted by an
  administrator or a user with collection management
  (`BoxSet.IsAuthorizedToDelete`), a playlist by its owner or an
  administrator. Media are deleted in the *arr manager, and the folder
  watcher drops the item. foxden-web's deletion settings say so.
- `SaveTrickplayWithMedia` is accepted and stored, for the clients, but
  never acted on: sets are always made, kept and removed in the server's
  trickplay folder. A `<video>.trickplay` folder beside the media, such
  as one Jellyfin left, is only read (served when the server's folder
  lacks the sheet) and copied in by "Migrate Trickplay Image Location";
  it is never written, moved from, pruned or deleted
  (`trickplay_placement`, after the audit of 2026-12-18 found scans
  deleting them).
- `ServerConfiguration.CachePath` and `MetadataPath` are accepted,
  checked and stored (`POST /System/Configuration`). `MetadataPath` is
  never acted on: metadata always goes to `<data>/metadata`, and
  Foxden's General settings page leaves it out. A non-blank `CachePath`
  is the cache folder from the next start, before `--cachedir` as in
  Jellyfin (P36.4; it was stored with no effect until the seventh
  audit): `server_paths` reads it from `system.toml`, writing nothing,
  before the lock above is built from the folders. The General page
  shows it again. The dashboard's paths card shows the folders in use.
- Folders the server writes to are checked against the library folders
  with links resolved (`foxden_library::folder_overlap`):
  `TranscodingTempPath` and `TrickplayPath` when saved, the transcode
  folder again before it is emptied at start, the trickplay folders
  before sets are written, removed or moved. A library folder must be
  absolute and apart from the data, configuration, cache, log,
  transcode and trickplay folders (`VirtualFolders`).
- A ruleset is never lifted, not even by `exec`: an in-place restart
  (`/System/Restart`) under systemd exits with status 75 instead, and
  the unit's `RestartForceExitStatus=75` starts a fresh process, so a
  folder configured since the start becomes writable. Without systemd
  the restart `exec`s as before, and such a folder stays read-only until
  the server is started anew.
- Kernels without Landlock (before 5.13, or with it off) run unlocked
  with a warning; `FOXDEN_SANDBOX=off` turns the lock (and ffmpeg's
  sandbox) off.

## Consequences

The server's code does not change the media; locked, it cannot either,
whatever runs inside it, and it cannot start a program from the media,
its data or the temporary folder. Client "Delete" for media goes away, a deliberate difference
from Jellyfin (where it is a per-user permission). Tests do not run
under the lock (it is process-wide and one-way); `ProcessLock` has its
own test on a thread of its own, and the server was checked under it
by hand (scan, playback, transcodes on ffmpeg and the GPU, subtitles,
backups).
