-- Insert or update a batch of items rows in one statement
-- (ItemRepository::save_many): one array per column; the two text[] columns
-- arrive as jsonb arrays because Postgres arrays cannot be ragged. A stored
-- row equal to the new one is left alone (no new row version), so saving an
-- unchanged item writes nothing.
INSERT INTO items (
    id, kind, parent_id, top_parent_id, owner_id, extra_type, series_id, season_id,
    clean_name, is_folder, is_virtual, is_locked, media_type, name, original_title,
    sort_name, forced_sort_name, path, presentation_unique_key,
    series_presentation_unique_key, user_data_key, overview, tagline, official_rating,
    custom_rating, community_rating, critic_rating, inherited_parental_rating_value,
    inherited_parental_rating_sub_value, unrated_type, premiere_date, production_year,
    start_date, end_date, index_number, parent_index_number, run_time_ticks,
    preferred_metadata_language, preferred_metadata_country_code, production_locations,
    locked_fields, date_created, date_modified, date_last_refreshed, date_last_saved,
    date_last_media_added, data, aspect_ratio
)
SELECT
    batch.id, batch.kind, batch.parent_id, batch.top_parent_id, batch.owner_id, batch.extra_type,
    batch.series_id, batch.season_id, batch.clean_name, batch.is_folder, batch.is_virtual,
    batch.is_locked, batch.media_type, batch.name, batch.original_title, batch.sort_name,
    batch.forced_sort_name, batch.path, batch.presentation_unique_key,
    batch.series_presentation_unique_key, batch.user_data_key, batch.overview, batch.tagline,
    batch.official_rating, batch.custom_rating, batch.community_rating, batch.critic_rating,
    batch.inherited_parental_rating_value, batch.inherited_parental_rating_sub_value,
    batch.unrated_type, batch.premiere_date, batch.production_year, batch.start_date,
    batch.end_date, batch.index_number, batch.parent_index_number, batch.run_time_ticks,
    batch.preferred_metadata_language, batch.preferred_metadata_country_code,
    ARRAY(SELECT jsonb_array_elements_text(batch.production_locations)),
    ARRAY(SELECT jsonb_array_elements_text(batch.locked_fields)), batch.date_created,
    batch.date_modified, batch.date_last_refreshed, batch.date_last_saved,
    batch.date_last_media_added, batch.data, batch.aspect_ratio
FROM unnest(
    $1::uuid[], $2::text[], $3::uuid[], $4::uuid[], $5::uuid[], $6::text[], $7::uuid[],
    $8::uuid[], $9::text[], $10::bool[], $11::bool[], $12::bool[], $13::text[],
    $14::text[], $15::text[], $16::text[], $17::text[], $18::text[], $19::text[],
    $20::text[], $21::text[], $22::text[], $23::text[], $24::text[], $25::text[],
    $26::real[], $27::real[], $28::int4[], $29::int4[], $30::text[], $31::timestamptz[],
    $32::int4[], $33::timestamptz[], $34::timestamptz[], $35::int4[], $36::int4[],
    $37::int8[], $38::text[], $39::text[], $40::jsonb[], $41::jsonb[],
    $42::timestamptz[], $43::timestamptz[], $44::timestamptz[], $45::timestamptz[],
    $46::timestamptz[], $47::jsonb[], $48::text[]
) AS batch (
    id, kind, parent_id, top_parent_id, owner_id, extra_type, series_id, season_id,
    clean_name, is_folder, is_virtual, is_locked, media_type, name, original_title,
    sort_name, forced_sort_name, path, presentation_unique_key,
    series_presentation_unique_key, user_data_key, overview, tagline, official_rating,
    custom_rating, community_rating, critic_rating, inherited_parental_rating_value,
    inherited_parental_rating_sub_value, unrated_type, premiere_date, production_year,
    start_date, end_date, index_number, parent_index_number, run_time_ticks,
    preferred_metadata_language, preferred_metadata_country_code, production_locations,
    locked_fields, date_created, date_modified, date_last_refreshed, date_last_saved,
    date_last_media_added, data, aspect_ratio
)
ON CONFLICT (id) DO UPDATE SET
    kind = EXCLUDED.kind, parent_id = EXCLUDED.parent_id,
    top_parent_id = EXCLUDED.top_parent_id, owner_id = EXCLUDED.owner_id,
    extra_type = EXCLUDED.extra_type, series_id = EXCLUDED.series_id,
    season_id = EXCLUDED.season_id, clean_name = EXCLUDED.clean_name,
    is_folder = EXCLUDED.is_folder, is_virtual = EXCLUDED.is_virtual,
    is_locked = EXCLUDED.is_locked, media_type = EXCLUDED.media_type,
    name = EXCLUDED.name, original_title = EXCLUDED.original_title,
    sort_name = EXCLUDED.sort_name, forced_sort_name = EXCLUDED.forced_sort_name,
    path = EXCLUDED.path, presentation_unique_key = EXCLUDED.presentation_unique_key,
    series_presentation_unique_key = EXCLUDED.series_presentation_unique_key,
    user_data_key = EXCLUDED.user_data_key, overview = EXCLUDED.overview,
    tagline = EXCLUDED.tagline, official_rating = EXCLUDED.official_rating,
    custom_rating = EXCLUDED.custom_rating,
    community_rating = EXCLUDED.community_rating,
    critic_rating = EXCLUDED.critic_rating,
    inherited_parental_rating_value = EXCLUDED.inherited_parental_rating_value,
    inherited_parental_rating_sub_value = EXCLUDED.inherited_parental_rating_sub_value,
    unrated_type = EXCLUDED.unrated_type, premiere_date = EXCLUDED.premiere_date,
    production_year = EXCLUDED.production_year, start_date = EXCLUDED.start_date,
    end_date = EXCLUDED.end_date, index_number = EXCLUDED.index_number,
    parent_index_number = EXCLUDED.parent_index_number,
    run_time_ticks = EXCLUDED.run_time_ticks,
    preferred_metadata_language = EXCLUDED.preferred_metadata_language,
    preferred_metadata_country_code = EXCLUDED.preferred_metadata_country_code,
    production_locations = EXCLUDED.production_locations,
    locked_fields = EXCLUDED.locked_fields, date_created = EXCLUDED.date_created,
    date_modified = EXCLUDED.date_modified,
    date_last_refreshed = EXCLUDED.date_last_refreshed,
    date_last_saved = EXCLUDED.date_last_saved,
    date_last_media_added = EXCLUDED.date_last_media_added, data = EXCLUDED.data,
    aspect_ratio = EXCLUDED.aspect_ratio
WHERE ROW(items.*) IS DISTINCT FROM ROW(EXCLUDED.*)
