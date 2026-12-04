# 0014. Libraries are stored in the database

## Context

Jellyfin keeps each library (virtual folder) as a directory
`<data>/root/default/<Name>` holding a `<type>.collection` marker, one
`.mblink` shortcut per media path and `options.xml`, and keeps the media
paths twice (shortcuts and `PathInfos`), syncing them on every change. A
rename moves the directory, which gives the library a new item id.

## Decision

A `libraries` table holds one row per library: its id, name, collection
type and the library options as JSON (Jellyfin's property names, so
partial or older rows load with Jellyfin's defaults). The media paths live
only in the options' `PathInfos`; the API's `Locations` are derived from
them. The id is Jellyfin's `CollectionFolder` id for
`root/default/<Name>` at creation and stays the same across renames.

## Consequences

Library changes are transactional and need no directory juggling or
monitor pauses. Wire shapes are unchanged; a renamed library keeps its id
(and the user data on it). The importer (Phase 18) reads Jellyfin's
directories into rows.
