//! Library scans: walking, resolving, building, metadata and saving.

mod library_cleanup;
mod library_scan;

pub use library_cleanup::remove_deleted_libraries;
pub use library_scan::ScanReport;
pub use library_scan::ScanSettings;
pub use library_scan::scan_library;
