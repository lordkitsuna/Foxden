-- DisplayPreferencesRepository::save: insert or replace one row.
INSERT INTO display_preferences (user_id, item_id, client, show_sidebar,
    show_backdrop, scroll_direction, index_by, skip_forward_length,
    skip_backward_length, chromecast_version, enable_next_video_info_overlay,
    dashboard_theme, tv_home, home_section_orders, home_section_kinds, sort_by,
    sort_order, remember_indexing, remember_sorting, custom_keys, custom_values)
VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16,
    $17, $18, $19, $20, $21)
ON CONFLICT (user_id, item_id, client) DO UPDATE SET
    show_sidebar = EXCLUDED.show_sidebar,
    show_backdrop = EXCLUDED.show_backdrop,
    scroll_direction = EXCLUDED.scroll_direction,
    index_by = EXCLUDED.index_by,
    skip_forward_length = EXCLUDED.skip_forward_length,
    skip_backward_length = EXCLUDED.skip_backward_length,
    chromecast_version = EXCLUDED.chromecast_version,
    enable_next_video_info_overlay = EXCLUDED.enable_next_video_info_overlay,
    dashboard_theme = EXCLUDED.dashboard_theme,
    tv_home = EXCLUDED.tv_home,
    home_section_orders = EXCLUDED.home_section_orders,
    home_section_kinds = EXCLUDED.home_section_kinds,
    sort_by = EXCLUDED.sort_by,
    sort_order = EXCLUDED.sort_order,
    remember_indexing = EXCLUDED.remember_indexing,
    remember_sorting = EXCLUDED.remember_sorting,
    custom_keys = EXCLUDED.custom_keys,
    custom_values = EXCLUDED.custom_values
