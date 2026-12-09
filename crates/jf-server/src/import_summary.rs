//! `ImportSummary`: what `jellyfin-rs import` wrote, printed at its end.

use std::fmt;
use std::fmt::Display;
use std::fmt::Formatter;

use jf_api::JellyfinConfiguration;
use jf_import::ImportedRows;

/// The rows, configuration files and notes of a finished import.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportSummary {
    /// Rows copied, by table.
    pub rows: Vec<ImportedRows>,
    /// The configuration files imported, left out or partly reset.
    pub configuration: JellyfinConfiguration,
    /// What was left out of the database, and why.
    pub notes: Vec<String>,
}

impl Display for ImportSummary {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        writeln!(formatter, "Imported rows:")?;
        for table in &self.rows {
            if table.rows > 0 {
                writeln!(formatter, "  {}: {}", table.table, table.rows)?;
            }
        }
        let configuration = &self.configuration;
        if !configuration.imported.is_empty() {
            let files = configuration.imported.join(", ");
            writeln!(formatter, "Imported configuration: {files}")?;
        }
        let sections = [
            ("Configuration left out:", &configuration.left_out),
            ("Settings set back to our defaults:", &configuration.reset),
            ("Not imported:", &self.notes),
        ];
        for (heading, lines) in sections {
            if lines.is_empty() {
                continue;
            }
            writeln!(formatter, "{heading}")?;
            for line in lines {
                writeln!(formatter, "  {line}")?;
            }
        }
        Ok(())
    }
}
