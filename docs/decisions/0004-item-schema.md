# 0004. Item schema: core table plus family side tables

## Context

Jellyfin keeps every item in one `BaseItems` table: ~70 columns, most null
for any given kind, comma/pipe-joined strings for genres, studios, tags and
artists, and a serialized `Data` blob holding fields that have no column
(e.g. an episode's ending number). Queries filter on a handful of columns.

## Decision

- `items` holds what list queries filter, sort and join on: kind, parent,
  library, series/season links, name/sort name, dates, ratings, numbers,
  runtime, path, presentation keys, extra owner, flags, plus a generated
  full-text `tsvector` and a `pg_trgm` index on the name.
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
