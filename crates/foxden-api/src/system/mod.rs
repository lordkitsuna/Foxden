//! Server administration: system info, logs, backups, plugins and networking.

pub mod about_routes;
pub mod address_selector;
pub mod auto_discovery;
pub mod backup_archive;
pub mod backup_restore;
pub mod backup_routes;
pub mod branding_routes;
pub mod client_log_routes;
pub mod dashboard_routes;
pub mod drive_type_table;
pub mod environment_routes;
pub mod localization_routes;
pub mod log_archive;
pub mod log_files;
pub mod network_interface;
pub mod package_routes;
pub mod plugin_registration_routes;
pub mod plugin_routes;
pub mod plugin_settings_page;
pub mod published_override;
pub mod server_warnings_routes;
pub mod startup_routes;
pub mod storage_routes;
pub mod system_admin_routes;
pub mod system_routes;
