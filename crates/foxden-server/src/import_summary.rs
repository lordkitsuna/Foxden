//! `ImportSummary`: what `foxden import` wrote, printed at its end,
//! and `import_installation`, which writes it (ADR 0059).

use std::collections::BTreeMap;
use std::fmt;
use std::fmt::Display;
use std::fmt::Formatter;
use std::fs;

use anyhow::Context;
use foxden_api::ConfigStore;
use foxden_api::JellyfinConfiguration;
use foxden_core::ItemId;
use foxden_core::ServerPaths;
use foxden_db::Database;
use foxden_import::ImportTarget;
use foxden_import::ImportedRows;
use foxden_import::JellyfinImport;
use foxden_import::JellyfinSource;

/// The rows, configuration files and notes of a finished import.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportSummary {
    /// Rows copied, by table.
    pub rows: Vec<ImportedRows>,
    /// The configuration files imported, left out or partly reset.
    pub configuration: JellyfinConfiguration,
    /// What was left out of the database, and why.
    pub notes: Vec<String>,
    /// Items with a new id because their media folder moved: Jellyfin's
    /// id with ours.
    pub moved_ids: BTreeMap<ItemId, ItemId>,
}

impl Display for ImportSummary {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        writeln!(formatter, "Imported rows:")?;
        for table in &self.rows {
            if table.rows > 0 {
                writeln!(formatter, "  {}: {}", table.table, table.rows)?;
            }
        }
        if !self.moved_ids.is_empty() {
            writeln!(
                formatter,
                "Items with new ids (their media folder moved): {}",
                self.moved_ids.len()
            )?;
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

/// Imports `source` into `database` and the server at `paths`: the
/// configuration files are tried on a scratch copy first, so a file this
/// server cannot read stops the import before anything is kept; then the
/// database (refused unless it is new, all or nothing), then the
/// configuration files for real.
///
/// # Errors
/// The installation cannot be read, the database is not new, or a write
/// fails.
pub async fn import_installation(
    source: &JellyfinSource,
    paths: &ServerPaths,
    database: &Database,
) -> anyhow::Result<ImportSummary> {
    let target = ImportTarget {
        data_dir: &paths.data_dir,
        config_dir: &paths.config_dir,
        trickplay_dir: paths.trickplay.root(),
    };
    let import = JellyfinImport::read(source, &target).context("reading the installation")?;
    check_configuration(source, paths)?;
    let rows = import
        .write(database)
        .await
        .context("writing the database")?;
    let store = ConfigStore::open(&paths.config_dir).context("loading our configuration")?;
    let configuration = JellyfinConfiguration::import(&source.folders().config, &store)
        .context("importing the configuration files")?;
    Ok(ImportSummary {
        rows,
        configuration,
        notes: import.notes().to_vec(),
        moved_ids: import.moved_ids(),
    })
}

/// Imports the configuration files into a scratch folder below the cache
/// folder, which is removed again.
fn check_configuration(source: &JellyfinSource, paths: &ServerPaths) -> anyhow::Result<()> {
    let scratch = paths.cache_dir.join("import-check");
    fs::create_dir_all(&scratch).with_context(|| format!("creating {}", scratch.display()))?;
    let checked = ConfigStore::open(&scratch)
        .context("opening a scratch configuration")
        .and_then(|store| {
            JellyfinConfiguration::import(&source.folders().config, &store)
                .context("reading the configuration files")
        });
    fs::remove_dir_all(&scratch).with_context(|| format!("removing {}", scratch.display()))?;
    checked.map(|_| ())
}
