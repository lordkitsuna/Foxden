-- Items with their side-table data (ItemRepository::get), in the order
-- of $1 (ids without duplicates): numbered once, as array_position per
-- row costs time quadratic in the ids (half a second for 14k).
-- Each side table is a lateral subquery kept apart (OFFSET 0): as plain
-- joins, PostgreSQL searched the orders of eight relations on every run
-- (1.5 to 2.5 ms of planning, more than running it for one item); one
-- order leaves 0.3 ms, and the lookups by primary key run as before.
SELECT i.id, i.kind, i.parent_id, i.top_parent_id, i.owner_id, i.extra_type,
       i.series_id, i.season_id,
       i.is_folder, i.is_virtual, i.is_locked, i.media_type,
       i.name, i.original_title, i.sort_name, i.forced_sort_name, i.path,
       i.presentation_unique_key, i.series_presentation_unique_key,
       i.user_data_key, i.overview, i.tagline, i.aspect_ratio,
       i.official_rating, i.custom_rating, i.community_rating, i.critic_rating,
       i.inherited_parental_rating_value, i.inherited_parental_rating_sub_value,
       i.unrated_type, i.premiere_date, i.production_year, i.start_date, i.end_date,
       i.index_number, i.parent_index_number, i.run_time_ticks,
       i.preferred_metadata_language, i.preferred_metadata_country_code,
       i.production_locations, i.locked_fields,
       i.date_created, i.date_modified, i.date_last_refreshed, i.date_last_saved,
       i.date_last_media_added, i.data,
       e.item_id IS NOT NULL AS "has_episode!",
       e.index_number_end AS "index_number_end?",
       e.airs_before_season AS "airs_before_season?",
       e.airs_after_season AS "airs_after_season?",
       e.airs_before_episode AS "airs_before_episode?",
       s.item_id IS NOT NULL AS "has_series!",
       s.status AS "series_status?",
       s.air_days AS "air_days?",
       s.air_time AS "air_time?",
       s.display_order AS "display_order?",
       b.item_id IS NOT NULL AS "has_box_set!",
       b.display_order AS "box_set_display_order?",
       a.item_id IS NOT NULL AS "has_audio!",
       a.album AS "album?",
       l.lufs AS "lufs?",
       a.normalization_gain AS "normalization_gain?",
       CASE WHEN a.item_id IS NULL THEN false
            ELSE EXISTS (SELECT 1 FROM media_streams m
                         WHERE m.item_id = i.id AND m.stream_type = 'Lyric')
       END AS "has_lyrics!",
       f.item_id IS NOT NULL AS "has_file!",
       f.size AS "size?",
       f.file_modified AS "file_modified?",
       f.container AS "container?",
       f.width AS "width?",
       f.height AS "height?",
       f.total_bitrate AS "total_bitrate?",
       f.has_subtitles AS "has_subtitles?",
       f.transport_timestamp AS "transport_timestamp?",
       f.peak_bitrate AS "peak_bitrate?",
       f.sidecar_files AS "sidecar_files?",
       f.hidden_sidecars AS "hidden_sidecars?"
FROM unnest($1::uuid[]) WITH ORDINALITY AS wanted (id, position)
JOIN items i ON i.id = wanted.id
LEFT JOIN LATERAL (SELECT * FROM episodes x WHERE x.item_id = i.id OFFSET 0) e ON true
LEFT JOIN LATERAL (SELECT * FROM series x WHERE x.item_id = i.id OFFSET 0) s ON true
LEFT JOIN LATERAL (SELECT * FROM box_sets x WHERE x.item_id = i.id OFFSET 0) b ON true
LEFT JOIN LATERAL (SELECT * FROM audio_items x WHERE x.item_id = i.id OFFSET 0) a ON true
LEFT JOIN LATERAL (SELECT * FROM item_loudness x WHERE x.item_id = i.id OFFSET 0) l ON true
LEFT JOIN LATERAL (SELECT * FROM item_files x WHERE x.item_id = i.id OFFSET 0) f ON true
ORDER BY wanted.position

