# 0023. Subtitle edits never touch media folders

## Context

Jellyfin's subtitle upload (`SubtitleManager.UploadSubtitle`) saves the
file beside the media when the library's `SaveSubtitlesWithMedia` is set
(the default), else in the item's internal metadata folder; deleting a
subtitle stream (`DeleteSubtitles`) deletes its file wherever it is.
docs/architecture.md section 1 makes media folders read-only (the *arr manager owns
them), and ADR 0018 applied that to image edits. Clients still expect
both endpoints to succeed (204).

## Decision

- Uploads (`POST /Videos/{itemId}/Subtitles`) are always saved in the
  item's internal metadata folder (`<data>/metadata/library/<2 hex>/<id>`)
  under Jellyfin's name (`<video stem>.<language>[.forced][.sdh].<format>`,
  `.0`, `.1`... when taken), whatever `SaveSubtitlesWithMedia` says. Scans
  find them there (P11.5c2 looks in that folder too).
- Deleting a stream whose file is in that folder deletes the file.
  Deleting a sidecar elsewhere (the media folder) leaves the file and
  hides it: the item records its path (`item_files.hidden_sidecars`) and
  scans leave it out for good; a file at another path is a new sidecar.
  Deleting an embedded stream fails as in Jellyfin (it has no file).
- After either, the item's file and sidecars are probed again at once
  (`ScanCoordinator::refresh_item_media`, the scan's own probe for one
  item), where Jellyfin queues a metadata refresh.

## Consequences

The library stays untouched and the *arr manager never sees files it did
not write. A hidden sidecar stays hidden even if the manager rewrites it
under the same name; renaming it brings it back.

## Lyrics (Phase 22, 2026-12-14)

The same holds for lyrics: the lyrics a scan takes from a track's tags,
and uploaded or downloaded lyrics, are written to the track's metadata
folder whatever `SaveLyricsWithMedia` says.
Uploading lyrics replaces the track's: its lyrics files in the metadata
folder are deleted, others hidden. Deleting lyrics does the same, and the
deleted file stays hidden so a scan does not write the tags' lyrics to
it again; an upload to that name shows it again.
