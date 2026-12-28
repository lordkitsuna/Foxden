# 0029. Backups in our own format, behind Jellyfin's routes

## Context

Jellyfin 10.11 backs up into `<data>/backups/jellyfin-backup-<local
time>.zip`: `manifest.json` (server and backup engine versions, date,
options, table names), the database as one JSON array per Entity
Framework table, the configuration folder and chosen data folders. The
dashboard lists, creates and restores these through `/Backup`. Our
database is PostgreSQL with a different schema, so Jellyfin's database
entries cannot be produced or read, and a Jellyfin archive cannot be
restored here (the importer, Phase 18, is for that).

## Decision

Keep Jellyfin's routes, file names, folder and manifest shape; change
the content:
- The archive is a zip (deflate) with `manifest.json` holding Jellyfin's
  manifest fields (`ServerVersion` our version, `BackupEngineVersion`
  `rs-1`, `DateCreated`, `Options`, `DatabaseTables` our table names)
  plus `Migrations`, the applied migration versions.
- `Database/<table>.copy`: each table in PostgreSQL's `COPY` text format,
  all read in one repeatable-read snapshot, so the backup is consistent
  while the server runs. No `pg_dump` is needed.
- `Config/`: every file of the configuration folder. `Data/`: the
  internal data folder without `backups/` (and without the subtitle cache
  unless `Subtitles`, and without trickplay sets; it holds the uploaded
  splash screen, which `branding.toml` in `Config/` names, since
  2026-12-27); `Metadata/` when
  `Metadata` is chosen; `Trickplay/` the trickplay folder when
  `Trickplay` is chosen (ADR 0071; restored into the folder in use,
  as are an older backup's `Data/trickplay` files). `Database` false leaves out
  the tables, as in Jellyfin.
- Restore (`POST /Backup/Restore`) restarts the server, which restores
  before anything else runs: the files are put back first, then in one
  transaction every table is emptied and filled from the archive and
  identity sequences are moved past the restored rows (either order is
  safe, as nothing serves yet; corrected 2026-12-27 to match
  `backup_restore`). Only archives with exactly
  this server's migrations are restored (a different schema cannot take
  the rows); others are refused before restarting (400).
- Creating a backup needs 5 GiB free in the backup folder, as in
  Jellyfin.

## Consequences

Backups are portable between hosts of this server at the same schema
version, with any PostgreSQL that reads its own `COPY` text. Archives
from Jellyfin, or from other schema versions of this server, are listed
but not restored. A restore replaces the whole database.
