//! `SourceReport`: what a Jellyfin installation holds, before importing
//! (`foxden-server import --dry-run`).

use std::fmt;
use std::fmt::Display;
use std::fmt::Formatter;

use crate::jellyfin_source::SourceFolders;

/// What a Jellyfin installation holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceReport {
    /// The program data folder as Jellyfin saw it.
    pub stored_program_data: String,
    /// Its folders on this host.
    pub folders: SourceFolders,
    /// Rows per table.
    pub tables: Vec<TableCount>,
    /// Items per .NET type.
    pub item_kinds: Vec<KindCount>,
    /// The library folders in `root/default`.
    pub libraries: Vec<String>,
}

/// A table's row count.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableCount {
    /// The table's name in `jellyfin.db`.
    pub table: String,
    /// How many rows it holds.
    pub rows: i64,
}

/// How many items have one .NET type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KindCount {
    /// The full type name, as `BaseItems.Type` stores it.
    pub type_name: String,
    /// How many items have this type.
    pub items: i64,
}

impl SourceReport {
    /// The row count of `table`, when counted.
    #[must_use]
    pub fn rows(&self, table: &str) -> Option<i64> {
        self.tables
            .iter()
            .find(|count| count.table == table)
            .map(|count| count.rows)
    }
}

impl Display for SourceReport {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        let folders = &self.folders;
        writeln!(
            formatter,
            "Jellyfin installation at {} (stored as {})",
            folders.program_data.display(),
            self.stored_program_data
        )?;
        writeln!(formatter, "  configuration: {}", folders.config.display())?;
        writeln!(formatter, "  metadata:      {}", folders.metadata.display())?;
        writeln!(formatter, "Libraries: {}", self.libraries.join(", "))?;
        writeln!(formatter, "Tables:")?;
        for count in &self.tables {
            writeln!(formatter, "  {:<30} {:>8}", count.table, count.rows)?;
        }
        writeln!(formatter, "Items by type:")?;
        for kind in &self.item_kinds {
            let short = kind.type_name.rsplit('.').next().unwrap_or(&kind.type_name);
            writeln!(formatter, "  {short:<30} {:>8}", kind.items)?;
        }
        Ok(())
    }
}
