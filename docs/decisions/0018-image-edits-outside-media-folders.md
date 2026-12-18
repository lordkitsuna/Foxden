# 0018. Image edits never touch media folders

## Context

Jellyfin's image editing writes into the library: an uploaded image may
be saved beside the media, deleting an image deletes its file (folder
artwork included), and reordering backdrops renames their files. docs/architecture.md
section 1 makes media folders read-only (the *arr manager owns them).
Clients still expect these endpoints to succeed (204).

## Decision

- Uploaded item images (`POST /Items/{itemId}/Images/...`) are stored
  under `<data>/metadata/library/<2 hex>/<id>/` with source `Uploaded`.
  A singular kind replaces the item's image of that kind; a backdrop is
  appended. Scans keep uploads, and an uploaded singular image keeps
  winning over folder, NFO and embedded images of its kind.
- Deleting an uploaded image deletes its file. Deleting any other image
  (folder artwork, NFO, embedded) leaves the file and hides the image:
  the item remembers it (kind and path, table `hidden_images`) and scans
  leave it out for good; a file at another path (renamed by the manager)
  is new artwork.
- Reordering (`.../Index?newIndex=`) changes the stored order only; for
  folder backdrops the next scan restores the folder order (files are
  never renamed).

## Consequences

The library stays untouched; image edits survive rescans except backdrop
order for folder artwork. Hidden images need a small table and a filter
in scans.
