-- The 2026-12-22 audit: indexes for lookups that scanned their table, and
-- none for those no query reads (each costs every write of its table).

-- Read by no query: presentation keys are only stored and returned,
-- streams are never looked up by language, linked children only by
-- their parent.
DROP INDEX items_presentation_key;
DROP INDEX items_series_key;
DROP INDEX media_streams_type_language;
DROP INDEX linked_children_child;

-- Exact names of a kind (artists by name on music pages, favourite
-- people): items_kind_sort_name cannot serve them.
CREATE INDEX items_kind_name ON items (kind, name);

-- `starts_with(path, ...)` (everything under a folder) can use a btree
-- only through the pattern operator class under a collation other than
-- C; equality lookups use it as well.
DROP INDEX items_path;
CREATE INDEX items_path ON items (path text_pattern_ops);

-- Webhooks look provider ids up ignoring case.
DROP INDEX item_provider_ids_lookup;
CREATE INDEX item_provider_ids_lookup ON item_provider_ids (lower(provider), lower(value));

-- /Persons?searchTerm= matches `upper(name) LIKE '%term%'`.
DROP INDEX people_name_trgm;
CREATE INDEX people_name_upper_trgm ON people USING gin (upper(name) gin_trgm_ops);

-- Cascading deletes from items and users.
CREATE INDEX hidden_resume_items_item ON hidden_resume_items (item_id);
CREATE INDEX playback_decisions_user ON playback_decisions (user_id);
