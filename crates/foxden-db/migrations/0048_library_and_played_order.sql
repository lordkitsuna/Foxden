-- The 2026-12-25 audit: indexes that let two sorted pages stop at their
-- end instead of reading every match (docs/performance.md).

-- Latest under one library (jellyfin-web asks per library, with no item
-- kinds): `i.top_parent_id = $n ORDER BY i.date_created DESC, ...`.
-- items_library_kind gave the library's items in no useful order, so every
-- one was read and sorted for a page of 16.
CREATE INDEX items_library_date_created ON items (top_parent_id, date_created DESC);

-- A user's rows newest played first (`ud.last_played_date DESC NULLS LAST`,
-- `sort_spec::push_order`): recently played lists (SortBy=DatePlayed with
-- IsPlayed) and the series Next Up starts from. Not partial: the sort puts
-- played rows without a date last, and a page may reach them.
CREATE INDEX user_data_played_date ON user_data (user_id, last_played_date DESC NULLS LAST);
