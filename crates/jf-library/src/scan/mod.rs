//! Library scans: walking, resolving, building, metadata and saving.

mod library_cleanup;
mod library_monitor;
mod library_scan;
mod scan_coordinator;

pub use library_cleanup::remove_deleted_libraries;
pub use library_monitor::MonitorSettings;
pub use library_monitor::run_library_monitor;
pub use library_scan::ScanReport;
pub use library_scan::ScanSettings;
pub use library_scan::scan_library;
pub use scan_coordinator::RefreshState;
pub use scan_coordinator::ScanConfig;
pub use scan_coordinator::ScanConfigSource;
pub use scan_coordinator::ScanCoordinator;
