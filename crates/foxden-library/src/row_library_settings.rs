//! `RowLibrarySettings`: what making a library kept as rows needs (the
//! Collections library, owned libraries).

use std::path::Path;

use chrono::DateTime;
use chrono::Utc;
use foxden_core::PathCase;

use crate::build::SortSettings;

/// What making a row library's folder items needs.
#[derive(Debug, Clone, Copy)]
pub struct RowLibrarySettings<'a> {
    /// The program data path.
    pub data_dir: &'a Path,
    pub path_case: PathCase,
    pub sort: &'a SortSettings,
    pub now: DateTime<Utc>,
}
