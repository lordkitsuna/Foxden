-- Continue Watching sorts a user's resumable rows by
-- `last_played_date DESC NULLS LAST` (SQLite's order, `sort_spec::push_order`).
-- `user_data_resume` was in the default `DESC` order, nulls first, which the
-- sort cannot use: every resumable row of the user was read, joined to its
-- item and sorted for a page of 12. In the sort's order the rows are read
-- newest first and the page stops at its end (docs/performance.md).
DROP INDEX user_data_resume;
CREATE INDEX user_data_resume ON user_data (user_id, last_played_date DESC NULLS LAST)
    WHERE playback_position_ticks > 0;
