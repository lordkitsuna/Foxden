//! Library scans: walking, resolving, building, metadata and saving.

mod auto_collections;
mod by_name_refresh;
mod change_hook;
mod extracted_data;
mod item_media_refresh;
mod library_changes;
mod library_cleanup;
mod library_monitor;
mod library_scan;
mod linked_folder_refresh;
mod playlist_file_links;
mod progress_hook;
mod scan_coordinator;

pub use auto_collections::gather_collections;
pub use by_name_refresh::ByNameReport;
pub use by_name_refresh::ByNameSettings;
pub use by_name_refresh::refresh_by_name_items;
pub use change_hook::ChangeHook;
pub use item_media_refresh::refresh_item_media;
pub use library_changes::ChangedItem;
pub use library_changes::LibraryChanges;
pub use library_cleanup::remove_deleted_libraries;
pub use library_monitor::MonitorSettings;
pub use library_monitor::run_library_monitor;
pub use library_scan::ScanReport;
pub use library_scan::ScanSettings;
pub use library_scan::scan_library;
pub use linked_folder_refresh::refresh_linked_folders;
pub use playlist_file_links::link_playlist_files;
pub use progress_hook::ProgressHook;
pub use progress_hook::ScanProgress;
pub use scan_coordinator::RefreshState;
pub use scan_coordinator::ScanConfig;
pub use scan_coordinator::ScanConfigSource;
pub use scan_coordinator::ScanCoordinator;
