-- Browse filters (P8.1a) match genres, studios, tags and artists the way
-- Jellyfin does: on the value's CleanValue (diacritics removed,
-- lowercased; foxden_core::clean_name), which SQL cannot compute. Rows saved
-- before this migration get lower(value) until their next save.

ALTER TABLE item_values ADD COLUMN clean_value text;
UPDATE item_values SET clean_value = lower(value);
ALTER TABLE item_values ALTER COLUMN clean_value SET NOT NULL;

DROP INDEX item_values_kind_lower;
CREATE INDEX item_values_kind_clean ON item_values (kind, clean_value);
