//! `ImportOptions`: `jellyfin-rs import`, the one-time import of a
//! Jellyfin 10.11 installation (ADR 0059).

use std::path::PathBuf;

use clap::Parser;
use jf_import::JellyfinSource;
use jf_import::PathMapping;
use jf_import::SourceOptions;

/// `jellyfin-rs import <program data> ...`.
#[derive(Debug, Clone, Parser)]
#[command(
    name = "jellyfin-rs import",
    about = "Imports a Jellyfin 10.11 installation (stop Jellyfin first)"
)]
pub struct ImportOptions {
    /// Jellyfin's program data folder (holding `data/jellyfin.db`; the
    /// container's `/config`, `/var/lib/jellyfin` for the packages).
    pub program_data: PathBuf,
    /// Jellyfin's configuration folder, when not `<program data>/config`
    /// (`/etc/jellyfin` for the packages).
    #[arg(long = "config-dir")]
    pub config_dir: Option<PathBuf>,
    /// A folder that moved, as `old=new` (media roots; the program data
    /// folder as Jellyfin saw it is mapped already). Repeatable.
    #[arg(long = "map", value_name = "OLD=NEW")]
    pub mappings: Vec<String>,
    /// Only report what the installation holds.
    #[arg(long = "dry-run")]
    pub dry_run: bool,
}

impl ImportOptions {
    /// Runs the import.
    ///
    /// # Errors
    /// The installation cannot be read, or the import is not available
    /// yet (Phase 18 adds it step by step; `--dry-run` reports).
    pub fn run(&self) -> anyhow::Result<()> {
        use anyhow::Context;

        let mut mappings = Vec::new();
        for mapping in &self.mappings {
            let parsed: PathMapping = mapping.parse()?;
            mappings.push(parsed);
        }
        let source = JellyfinSource::open(&SourceOptions {
            program_data: self.program_data.clone(),
            config_dir: self.config_dir.clone(),
            mappings,
        })
        .with_context(|| format!("opening {}", self.program_data.display()))?;
        let report = source.report().context("reading the installation")?;
        print!("{report}");
        if self.dry_run {
            return Ok(());
        }
        anyhow::bail!("importing is not available yet; use --dry-run to see what would be imported")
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

    #[test]
    fn imports_are_not_available_yet() {
        let options = ImportOptions::parse_from(fixture_arguments(&[]));
        let error = options.run().expect_err("not yet");
        assert!(error.to_string().contains("--dry-run"), "{error}");
    }

    #[test]
    fn malformed_mappings_are_refused() {
        let options = ImportOptions::parse_from(["import", "/nowhere", "--map", "/media"]);
        let error = options.run().expect_err("a malformed mapping");
        assert!(error.to_string().contains("old=new"), "{error}");
    }
}
