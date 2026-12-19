//! `ImportOptions`: `foxden import`, the one-time import of a
//! Jellyfin 10.11 installation (ADR 0059).

use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::Context;
use clap::Parser;
use foxden_api::trickplay_storage;
use foxden_core::ServerPaths;
use foxden_db::Database;
use foxden_db::PoolOptions;
use foxden_import::JellyfinSource;
use foxden_import::PathMapping;
use foxden_import::SourceOptions;

use crate::startup_options;

/// The import writes in one transaction; a few connections suffice.
const POOL_OPTIONS: PoolOptions = PoolOptions {
    max_connections: 4,
    acquire_timeout: Duration::from_secs(30),
};

/// `foxden import <program data> ...`.
#[derive(Debug, Clone, Parser)]
#[command(
    name = "foxden import",
    about = "Imports a Jellyfin 10.11 installation into a new Foxden installation (stop Jellyfin first)"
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
        let trickplay =
            trickplay_storage::resolve(&paths).context("choosing the trickplay folder")?;
        let paths = paths.with_trickplay(trickplay);
        tokio::runtime::Runtime::new()
            .context("starting the async runtime")?
            .block_on(async {
                let database = Database::connect(database_url, POOL_OPTIONS)
                    .await
                    .context("connecting to PostgreSQL and migrating")?;
                let summary =
                    foxden_server::import_installation(&source, &paths, &database).await?;
                print!("{summary}");
                println!("Done; start Foxden with the same folders and database.");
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

    #[foxden_test_database::test]
    async fn the_fixture_imports_once(pool: sqlx::PgPool) {
        let database = Database::from_pool(pool).await.expect("migrates");
        let options = ImportOptions::parse_from(fixture_arguments(&[]));
        let source = options.open_source().expect("opens");
        let folder = tempfile::tempdir().expect("a folder");
        let paths = ServerPaths::new(folder.path(), None, None, None, Path::new("web"));
        paths.create_dirs().expect("folders");
        let summary = foxden_server::import_installation(&source, &paths, &database)
            .await
            .expect("imports");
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
        let again = foxden_server::import_installation(&source, &paths, &database).await;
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
