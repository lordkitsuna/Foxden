//! The foxden-server integration tests as one test program: one link
//! instead of one per file (each linked the whole dependency tree).

mod branding_routes;
mod denkeeper_pages;
mod devices_and_keys;
mod equalizer_pages;
mod example_plugin;
mod forgot_password_pages;
mod guest_links;
mod http_shell;
mod image_editor_pages;
mod imported_installation;
mod item_menu_pages;
mod library_structure_routes;
mod list_add_pages;
#[cfg(unix)]
mod listeners;
mod localization_routes;
mod lyrics_editor_pages;
mod metadata_editor_pages;
mod oidc_sign_in_pages;
mod page_guard;
mod player_pages;
mod profile_pages;
mod quick_connect;
mod quick_connect_pages;
mod sessions;
mod sign_in_pages;
mod startup_wizard;
mod subscriptions_pages;
mod subtitle_editor_pages;
mod sync_play;
mod sync_play_pages;
mod system_admin_routes;
mod system_routes;
mod user_login;
mod user_management;
mod web_pages;
mod web_socket;
