# 0059. Importing a Jellyfin 10.11 installation

## Context

Phase 18 moves an existing Jellyfin 10.11 server to jellyfin-rs. Its
state is spread over `data/jellyfin.db` (EF Core on SQLite: users,
items and their satellite tables, user data, devices, display
preferences), the config XML files, `root/default/<Library>/` (library
options and paths) and the metadata folder (images). Item ids are MD5
hashes of type and path in both servers (docs/architecture.md section 1), and user data
is keyed by the same `CustomDataKey` scheme.

## Decision

- Import into an **empty** jellyfin-rs database, once, in one
  transaction; the source folder is opened read-only and never changed.
- **Keep Jellyfin's ids** (items, users, libraries) rather than
  rescanning and matching: edited and locked metadata, images, people,
  user data, playlists and sessions carry over unchanged, and a scan
  afterwards finds nothing new.
- Require a database that Jellyfin 10.11 has already migrated (its
  `__EFMigrationsHistory`); older layouts (`library.db`, `users.db`)
  are refused with the advice to start Jellyfin 10.11 once.
- A new L3 crate `foxden-import` (after `foxden-providers`) reads the source
  (rusqlite with bundled SQLite, so hosts need no libsqlite3) and writes
  through foxden-db. Config XML becomes our TOML files in foxden-api's
  `config_store`, which owns their types; `foxden-server import` wires both.
- Paths are rewritten through `PathMap`: Jellyfin's virtual prefixes
  (`%AppDataPath%`, `%MetadataPath%`) and the source install's folders
  first, then any `--map old=new` given for media roots that moved.
  Image files in the source metadata folder are copied (hard-linked on
  the same file system) into ours, so the source can be removed.
- Tests run against a real Jellyfin 10.11.11 program data folder made
  by the official container over `testdata/media`
  (`scripts/gen-jellyfin-fixture.sh`), with the API answers Jellyfin
  gave recorded beside it for comparison.

## Consequences

A user moves by stopping Jellyfin, running `foxden-server import` on its
folder and starting jellyfin-rs; clients keep their tokens and ids.
Anything we do not model (plugin item types, plugin configuration,
Live TV tuner state) is reported and skipped, not guessed.

## Amendment (P18.6b): media that moved

An item's id is the hash of its path (relative to the program data
folder when below it), so media reached at another path here (`--map`)
would get new ids from the first scan, which would replace every such
item. The import therefore gives an item whose stored id is the hash of
its stored path the hash of its new path instead, and every row that
refers to it follows (links, credits, presentation keys made from the
id, media, images, user data, playlist and collection members, display
preferences, the activity log). Items in Jellyfin's own folders
(libraries, playlists, collections, and people unless the metadata
folder was set outside the program data folder) keep their ids.
Clients keep their ids only for media at the same path as before; the
user guide says so, and the import reports how many ids changed.


## Amendment (2026-12-30): Jellyfin's development line

People run Jellyfin's unstable builds (the development line after
10.11, `master`, which calls itself 13.0.0) and want to move from them.
No release of that line exists, and its schema moves between builds, so
the importer accepts its databases by migration name, as for 10.11: a
fixed list (`migration_history::DEVELOPMENT`) of the migrations up to
`master` of 2026-12-30, each read for what it changes in the tables
imported. A database with a migration outside both lists is still
refused; a later build is supported by reading its new migrations and
adding them.

Of those migrations only one changes what the importer reads: the
members of playlists and collections moved from each list's `Data` into
a `LinkedChildren` table. Where that table exists the importer reads it
and not `Data`. A second fixture, `testdata/jellyfin-unstable`, comes
from a pinned `jellyfin/jellyfin:unstable` image
(`scripts/gen-jellyfin-fixture.py --unstable`) through the same steps as
the 10.11 one.
