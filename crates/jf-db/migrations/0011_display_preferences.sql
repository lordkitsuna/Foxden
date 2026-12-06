-- Display preferences (P8.6b): one row per user, view id and client,
-- holding Jellyfin's DisplayPreferences, ItemDisplayPreferences, home
-- sections and custom item display preferences together (the API always
-- writes them together). Home sections and custom preferences are
-- parallel arrays, in key order.

CREATE TABLE display_preferences (
    user_id                         uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    item_id                         uuid NOT NULL,
    client                          text NOT NULL,
    show_sidebar                    boolean NOT NULL,
    show_backdrop                   boolean NOT NULL,
    scroll_direction                text NOT NULL,
    index_by                        text,
    skip_forward_length             integer NOT NULL,
    skip_backward_length            integer NOT NULL,
    chromecast_version              text NOT NULL,
    enable_next_video_info_overlay  boolean NOT NULL,
    dashboard_theme                 text,
    tv_home                         text,
    home_section_orders             integer[] NOT NULL,
    home_section_kinds              text[] NOT NULL,
    sort_by                         text NOT NULL,
    sort_order                      text NOT NULL,
    remember_indexing               boolean NOT NULL,
    remember_sorting                boolean NOT NULL,
    custom_keys                     text[] NOT NULL,
    custom_values                   text[] NOT NULL,
    PRIMARY KEY (user_id, item_id, client)
);
