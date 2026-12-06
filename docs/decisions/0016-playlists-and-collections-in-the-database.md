# 0016. Playlists and collections are stored in the database

## Context

Jellyfin keeps each playlist as `<data>/playlists/<Name>/playlist.xml`
and each collection as `<data>/collections/<Name> [boxset]/collection.xml`
(their items, owner, shares and settings), rewrites the file on every
change and reads it back on refresh. In the database, children are
`LinkedChildren` (paths or ids) inside the item's serialized data.

## Decision

Playlists and collections are items as in Jellyfin, with ids from the
same paths (`<data>/playlists/<Name>`, `<data>/collections/<Name>
[boxset]`), but no directories or XML files are written. Their ordered
children live in a `linked_children` table (parent, position, child
item id; children may be missing and come back under the same id), and
a playlist's owner, open access and shares in their own rows. The
playlists folder and the Collections library exist only as rows.

## Consequences

Edits are single transactions and need no file monitor pauses. Wire
shapes and ids match Jellyfin. Playlists can't be edited by hand on
disk, and `.m3u` playlists inside libraries are not covered by this
decision. The importer (Phase 18) reads Jellyfin's XML files into rows.
