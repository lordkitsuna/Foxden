//! `ImportOptions`: `jellyfin-rs import`, the one-time import of a
//! Jellyfin 10.11 installation (ADR 0059).

use std::fs;
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::Context;
use clap::Parser;
use jf_api::ConfigStore;
use jf_api::JellyfinConfiguration;
use jf_core::ServerPaths;
use jf_db::Database;
use jf_db::PoolOptions;
use jf_import::ImportTarget;
use jf_import::JellyfinImport;
use jf_import::JellyfinSource;
use jf_import::PathMapping;
use jf_import::SourceOptions;

use crate::import_summary::ImportSummary;
use crate::startup_options;

/// The import writes in one transaction; a few connections suffice.
const POOL_OPTIONS: PoolOptions = PoolOptions {
    max_connections: 4,
    acquire_timeout: Duration::from_secs(30),
};

/// `jellyfin-rs import <program data> ...`.
#[derive(Debug, Clone, Parser)]
#[command(
    name = "jellyfin-rs import",
    about = "Imports a Jellyfin 10.11 installation into a new jellyfin-rs one (stop Jellyfin first)"
)]
pub struct ImportOptions {
    /// Jellyfin's program data folder (holding `data/jellyfin.db`; the
    /// container's `/config`, `/var/lib/jellyfin` for the packages).
    pub program_data: PathBuf,
    /// Jellyfin's configuration folder, when not `<program data>/config`
    /// (`/etc/jellyfin` for the packages).
    #[arg(long = "jellyfin-config-dir")]
    pub jellyfin_config_dir: Option<PathBuf>,
    /// A folder that moved, as `old=new` (media roots; the program data
    /// folder as Jellyfin saw it is mapped already). Repeatable.
    #[arg(long = "map", value_name = "OLD=NEW")]
    pub mappings: Vec<String>,
    /// Only report what the installation holds.
    #[arg(long = "dry-run")]
    pub dry_run: bool,
    /// This server's data folder, as when starting it.
    #[arg(short = 'd', long = "datadir", env = "JELLYFIN_DATA_DIR")]
    pub data_dir: Option<PathBuf>,
    /// This server's configuration folder, as when starting it.
    #[arg(short = 'c', long = "configdir", env = "JELLYFIN_CONFIG_DIR")]
    pub config_dir: Option<PathBuf>,
    /// This server's PostgreSQL database, which must hold no users,
    /// libraries or items yet.
    #[arg(long = "database-url", env = "DATABASE_URL", hide_env_values = true)]
    pub database_url: Option<String>,
}

impl ImportOptions {
    /// Reports the installation and, unless `--dry-run`, imports it.
    ///
    /// # Errors
    /// The installation cannot be read, the database is not new, or a
    /// write fails.
    pub fn run(&self) -> anyhow::Result<()> {
        let source = self.open_source()?;
        let report = source.report().context("reading the installation")?;
        print!("{report}");
        if self.dry_run {
            return Ok(());
        }
        let database_url = self
            .database_url
            .as_deref()
            .context("importing needs --database-url or DATABASE_URL")?;
        let data_dir = startup_options::data_dir(self.data_dir.as_deref());
        let paths = ServerPaths::new(
            &data_dir,
            self.config_dir.as_deref(),
            None,
            None,
            Path::new("web"),
        );
        paths.create_dirs().context("creating server folders")?;
        tokio::runtime::Runtime::new()
            .context("starting the async runtime")?
            .block_on(async {
                let database = Database::connect(database_url, POOL_OPTIONS)
                    .await
                    .context("connecting to PostgreSQL and migrating")?;
                let summary = import(&source, &paths, &database).await?;
                print!("{summary}");
                println!("Done; start jellyfin-rs with the same folders and database.");
                anyhow::Ok(())
            })
    }

    fn open_source(&self) -> anyhow::Result<JellyfinSource> {
        let mut mappings = Vec::new();
        for mapping in &self.mappings {
            let parsed: PathMapping = mapping.parse()?;
            mappings.push(parsed);
        }
        JellyfinSource::open(&SourceOptions {
            program_data: self.program_data.clone(),
            config_dir: self.jellyfin_config_dir.clone(),
            mappings,
        })
        .with_context(|| format!("opening {}", self.program_data.display()))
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
pub async fn import(
    source: &JellyfinSource,
    paths: &ServerPaths,
    database: &Database,
) -> anyhow::Result<ImportSummary> {
    let target = ImportTarget {
        data_dir: &paths.data_dir,
        config_dir: &paths.config_dir,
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

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_arguments(extra: &[&str]) -> Vec<String> {
        let fixture = concat!(env!("CARGO_MANIFEST_DIR"), "/../../testdata/jellyfin-10.11");
        let mut arguments = vec![
            "import".to_owned(),
            format!("{fixture}/program-data"),
            "--map".to_owned(),
            format!("/media={fixture}/media"),
        ];
        arguments.extend(extra.iter().map(|argument| (*argument).to_owned()));
        arguments
    }

    #[test]
    fn dry_runs_report_the_fixture() {
        let options = ImportOptions::parse_from(fixture_arguments(&["--dry-run"]));
        assert_eq!(options.mappings.len(), 1, "{options:?}");
        options.run().expect("the report");
    }

    #[sqlx::test(migrator = "jf_db::MIGRATOR")]
    async fn the_fixture_imports_once(pool: sqlx::PgPool) {
        let database = Database::from_pool(pool).await.expect("migrates");
        let options = ImportOptions::parse_from(fixture_arguments(&[]));
        let source = options.open_source().expect("opens");
        let folder = tempfile::tempdir().expect("a folder");
        let paths = ServerPaths::new(folder.path(), None, None, None, Path::new("web"));
        paths.create_dirs().expect("folders");
        let summary = import(&source, &paths, &database).await.expect("imports");
        let users = summary.rows.iter().find(|table| table.table == "users");
        assert_eq!(users.map(|table| table.rows), Some(2), "{summary}");
        assert!(
            summary
                .configuration
                .imported
                .iter()
                .any(|file| file == "system.xml"),
            "{summary}"
        );
        let again = import(&source, &paths, &database).await;
        let error = again.expect_err("a second import is refused");
        assert!(format!("{error:#}").contains("new database"), "{error:#}");
    }

    #[test]
    fn malformed_mappings_are_refused() {
        let options = ImportOptions::parse_from(["import", "/nowhere", "--map", "/media"]);
        let error = options.run().expect_err("a malformed mapping");
        assert!(error.to_string().contains("old=new"), "{error}");
    }
}
