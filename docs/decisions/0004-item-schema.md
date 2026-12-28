# 0004. Item schema: core table plus family side tables

## Context

Jellyfin keeps every item in one `BaseItems` table: ~70 columns, most null
for any given kind, comma/pipe-joined strings for genres, studios, tags and
artists, and a serialized `Data` blob holding fields that have no column
(e.g. an episode's ending number). Queries filter on a handful of columns.

## Decision

- `items` holds what list queries filter, sort and join on: kind, parent,
  library, series/season links, name/sort name, dates, ratings, numbers,
  runtime, path, presentation keys, extra owner, flags, and the
  `clean_name` search key with `pg_trgm` indexes (see Revision).
- Family side tables (`episodes`, `series`, `audio_items`, `item_files`)
  hold typed per-kind data, one row per item.
- Many-valued data is normalized: `item_values` + links (genres, studios,
  tags, artists), `people` + `item_people`, `item_provider_ids`, and an
  `item_ancestors` closure table with depth. Locked fields are a `text[]`.
- `data jsonb` only for rarely used provider fields (remote trailers, ...).
- Enum-valued columns store the API names, checked by `CHECK` constraints.

## Consequences

Item reads join side tables, which the DTO builder batch-loads per page.
The jellyfin.db importer (Phase 18) must split rows and parse the joined
strings and `Data`.

## Revision (P3.6, design review)

- Search follows Jellyfin exactly: substring of `clean_name` (diacritics
  removed with the Diacritics 4.0.17 tables, lowercased) or the original
  title, ranked exact > prefix + space > prefix > contains. The word-based
  `tsvector` is gone; trigram indexes serve `LIKE '%term%'`.
- Series and season names are not copied onto episodes; they are read from
  the series/season rows, so renames never leave stale copies.
- User permissions are typed columns with Jellyfin's defaults instead of
  key/value rows.

## Revision (P35, migration 0050)

- `box_sets` joins the family side tables: a collection's
  `DisplayOrder` (an `ItemSortBy` name, default `PremiereDate`), as
  `series` keeps a series' display order.
- A video's `AspectRatio` (NFO or edit, free text) is an `items` column
  although nothing filters on it: there is no video side table, and
  `item_files` holds what probing finds, which a scan rewrites. A new
  table for one text field would cost a join on every item read.
