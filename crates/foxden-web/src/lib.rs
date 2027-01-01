//! The web client (ADR 0007, ADR 0032): pages rendered on the server
//! (feature `ssr`, an axum router foxden-server nests) and the interactive
//! parts as WASM islands (feature `hydrate`, `cargo xtask web-build`).

// Leptos's typed views of a whole page (the player island inside the
// item page) need more than the default 128 levels to lay out.
#![recursion_limit = "256"]

mod app_fullscreen;
mod ass_canvas;
mod ass_overlay;
mod audio_only_switch;
mod base_url;
mod browser_api;
mod browser_cookie;
mod browser_settings;
mod browser_time;
mod clock_sync;
mod device_profile;
mod fallback_fonts;
mod fmp4_codecs;
mod group_follow;
mod group_message;
mod hls_loader;
mod hls_playlist;
mod instant_mix;
mod local_settings;
mod media_play;
mod media_session;
mod media_support;
mod multi_select;
mod music_deck;
mod music_gain;
mod music_group;
mod music_lyrics;
mod music_now_playing;
mod music_playback;
mod music_player;
mod music_queue;
mod native_group_media;
mod native_player;
mod playback_info;
mod playback_report;
mod playback_session;
mod player;
mod player_keys;
mod player_osd;
mod player_stats;
mod profile_limits;
mod remote_command;
mod section_order;
mod segment_skipper;
mod sleep_timer;
mod sparse_font;
mod subtitle_style;
mod subtitle_track;
mod subtitles;
mod sync_play_bar;
mod sync_play_client;
mod sync_play_follower;
mod sync_play_link;
mod sync_play_room;
mod ticks;
mod track_item;
mod trickplay;
mod up_next;
mod utc_time;
mod video_player;

#[cfg(feature = "ssr")]
mod about_page;
#[cfg(feature = "ssr")]
mod access_list;
#[cfg(feature = "ssr")]
mod activity_page;
#[cfg(feature = "ssr")]
mod api_client;
#[cfg(feature = "ssr")]
mod api_extensions;
#[cfg(feature = "ssr")]
mod api_keys_page;
#[cfg(feature = "ssr")]
mod app_shell;
#[cfg(feature = "ssr")]
mod asset;
#[cfg(feature = "ssr")]
mod backups_page;
#[cfg(feature = "ssr")]
mod base_path;
#[cfg(feature = "ssr")]
mod blurhash;
#[cfg(feature = "ssr")]
mod branding_page;
#[cfg(feature = "ssr")]
mod caller;
#[cfg(feature = "ssr")]
mod card_menu;
#[cfg(feature = "ssr")]
mod card_picture;
#[cfg(feature = "ssr")]
mod card_section;
#[cfg(feature = "ssr")]
mod client_host;
#[cfg(feature = "ssr")]
mod collection_add_page;
#[cfg(feature = "ssr")]
mod config_form;
#[cfg(feature = "ssr")]
mod dashboard_nav;
#[cfg(feature = "ssr")]
mod dashboard_page;
#[cfg(feature = "ssr")]
mod devices_page;
#[cfg(feature = "ssr")]
mod display_choices;
#[cfg(feature = "ssr")]
mod display_settings_page;
#[cfg(feature = "ssr")]
mod edit_outcome;
#[cfg(feature = "ssr")]
mod episode_credits;
#[cfg(feature = "ssr")]
mod episode_gap;
#[cfg(feature = "ssr")]
mod episode_list;
mod episode_search_run;
mod equalizer_chain;
#[cfg(feature = "ssr")]
mod equalizer_settings_page;
#[cfg(feature = "ssr")]
mod favorites_page;
#[cfg(feature = "ssr")]
mod filter_panel;
#[cfg(feature = "ssr")]
mod folder_browser;
#[cfg(feature = "ssr")]
mod forgot_password_page;
mod gap_verdict;
#[cfg(feature = "ssr")]
mod guest_page;
#[cfg(feature = "ssr")]
mod home_layout;
#[cfg(feature = "ssr")]
mod home_page;
#[cfg(feature = "ssr")]
mod home_rows;
#[cfg(feature = "ssr")]
mod home_sections;
#[cfg(feature = "ssr")]
mod home_settings_page;
#[cfg(feature = "ssr")]
mod https_request;
#[cfg(feature = "ssr")]
mod icon;
#[cfg(feature = "ssr")]
mod image_editor_page;
#[cfg(feature = "ssr")]
mod item_actions;
#[cfg(feature = "ssr")]
mod item_delete_page;
#[cfg(feature = "ssr")]
mod item_details;
#[cfg(feature = "ssr")]
mod item_download;
#[cfg(feature = "ssr")]
mod item_groups;
#[cfg(feature = "ssr")]
mod item_hero;
#[cfg(feature = "ssr")]
mod item_image;
#[cfg(feature = "ssr")]
mod item_link;
#[cfg(feature = "ssr")]
mod item_menu;
#[cfg(feature = "ssr")]
mod item_more_menu;
#[cfg(feature = "ssr")]
mod item_name;
#[cfg(feature = "ssr")]
mod item_page;
#[cfg(feature = "ssr")]
mod item_refresh_page;
#[cfg(feature = "ssr")]
mod item_row;
#[cfg(feature = "ssr")]
mod item_sections;
#[cfg(feature = "ssr")]
mod key_help;
#[cfg(feature = "ssr")]
mod libraries_page;
#[cfg(feature = "ssr")]
mod library_defaults;
#[cfg(feature = "ssr")]
mod library_filters;
#[cfg(feature = "ssr")]
mod library_manage_page;
#[cfg(feature = "ssr")]
mod library_page;
#[cfg(feature = "ssr")]
mod library_query;
#[cfg(feature = "ssr")]
mod library_scan_settings;
#[cfg(feature = "ssr")]
mod library_scans;
#[cfg(feature = "ssr")]
mod library_suggestions;
#[cfg(feature = "ssr")]
mod library_tile;
#[cfg(feature = "ssr")]
mod library_toolbar;
#[cfg(feature = "ssr")]
mod library_view;
#[cfg(feature = "ssr")]
mod list_entries;
#[cfg(feature = "ssr")]
mod local_fields;
#[cfg(feature = "ssr")]
mod login_form;
#[cfg(feature = "ssr")]
mod login_page;
#[cfg(feature = "ssr")]
mod logs_page;
#[cfg(feature = "ssr")]
mod lyrics_editor_page;
#[cfg(feature = "ssr")]
mod media_info_page;
#[cfg(feature = "ssr")]
mod metadata_editor_page;
#[cfg(feature = "ssr")]
mod music_entries;
#[cfg(feature = "ssr")]
mod music_rows;
#[cfg(feature = "ssr")]
mod name_tile;
#[cfg(feature = "ssr")]
mod network_settings;
#[cfg(feature = "ssr")]
mod oidc_sign_in_page;
#[cfg(feature = "ssr")]
mod page_branding;
#[cfg(feature = "ssr")]
mod page_error;
#[cfg(feature = "ssr")]
mod page_etag;
#[cfg(feature = "ssr")]
mod page_guard;
#[cfg(feature = "ssr")]
mod page_nonce;
#[cfg(feature = "ssr")]
mod page_shell;
#[cfg(feature = "ssr")]
mod pager;
#[cfg(feature = "ssr")]
mod people_editor;
#[cfg(feature = "ssr")]
mod person_card;
#[cfg(feature = "ssr")]
mod playback_settings;
#[cfg(feature = "ssr")]
mod playback_target;
#[cfg(feature = "ssr")]
mod playlist_add_page;
#[cfg(feature = "ssr")]
mod plugin_page;
#[cfg(feature = "ssr")]
mod plugins_page;
#[cfg(feature = "ssr")]
mod posted_form;
#[cfg(feature = "ssr")]
mod poster_card;
#[cfg(feature = "ssr")]
mod poster_grid;
#[cfg(feature = "ssr")]
mod profile_settings_page;
#[cfg(feature = "ssr")]
mod provider_button;
#[cfg(feature = "ssr")]
mod quick_connect_page;
#[cfg(feature = "ssr")]
mod quick_connect_settings_page;
#[cfg(feature = "ssr")]
mod rich_text;
#[cfg(feature = "ssr")]
mod saved_sort;
#[cfg(feature = "ssr")]
mod scene_row;
#[cfg(feature = "ssr")]
mod search_page;
#[cfg(feature = "ssr")]
mod selection_bar;
#[cfg(feature = "ssr")]
mod server_settings_page;
#[cfg(feature = "ssr")]
mod session_card;
#[cfg(feature = "ssr")]
mod settings_nav;
#[cfg(feature = "ssr")]
mod settings_store;
#[cfg(feature = "ssr")]
mod shell_data;
#[cfg(feature = "ssr")]
mod sign_in_page;
#[cfg(feature = "ssr")]
mod sign_in_settings_page;
#[cfg(feature = "ssr")]
mod sign_in_tab;
#[cfg(feature = "ssr")]
mod song_table;
#[cfg(feature = "ssr")]
mod spoiler_protection;
#[cfg(feature = "ssr")]
mod subscriptions_settings_page;
#[cfg(feature = "ssr")]
mod subtitle_editor_page;
#[cfg(feature = "ssr")]
mod sync_play_page;
#[cfg(feature = "ssr")]
mod sync_play_room_page;
#[cfg(feature = "ssr")]
mod tasks_page;
#[cfg(feature = "ssr")]
mod theme_media;
#[cfg(feature = "ssr")]
mod track_list;
#[cfg(feature = "ssr")]
mod translation_table;
#[cfg(feature = "ssr")]
mod translations;
#[cfg(feature = "ssr")]
mod tv_rows;
#[cfg(feature = "ssr")]
mod uploaded_image;
#[cfg(feature = "ssr")]
mod user_data_change;
#[cfg(feature = "ssr")]
mod user_edit_page;
#[cfg(feature = "ssr")]
mod user_settings_page;
#[cfg(feature = "ssr")]
mod users_page;
#[cfg(feature = "ssr")]
mod version_choice;
#[cfg(feature = "ssr")]
mod wasm_package;
#[cfg(feature = "ssr")]
mod web_router;
#[cfg(feature = "ssr")]
mod web_state;
#[cfg(feature = "ssr")]
mod webhooks_page;
#[cfg(feature = "ssr")]
mod wide_card;
#[cfg(feature = "ssr")]
mod wizard_page;

#[cfg(feature = "hydrate")]
mod hydrate;

#[cfg(feature = "ssr")]
pub use api_extensions::keep_api_extensions;
#[cfg(feature = "ssr")]
pub use base_path::BasePath;
#[cfg(feature = "ssr")]
pub use client_host::ClientHost;
#[cfg(feature = "ssr")]
pub use https_request::HttpsRequest;
#[cfg(feature = "ssr")]
pub use wasm_package::WasmPackage;
#[cfg(feature = "ssr")]
pub use web_router::web_router;
