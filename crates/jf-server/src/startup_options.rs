//! `StartupOptions`: command-line flags and environment variables, named as
//! Jellyfin's (`Jellyfin.Server/StartupOptions.cs`).

use std::env;
use std::net::SocketAddr;
use std::path::PathBuf;

use clap::Parser;

/// How the server was started.
#[derive(Debug, Clone, Parser)]
#[command(
    name = "jellyfin-rs",
    version,
    about = "A Jellyfin-compatible media server"
)]
pub struct StartupOptions {
    /// Data folder (default: `$XDG_DATA_HOME/jellyfin-rs`).
    #[arg(short = 'd', long = "datadir", env = "JELLYFIN_DATA_DIR")]
    pub data_dir: Option<PathBuf>,
    /// Web client files, served under `/web/`.
    #[arg(
        short = 'w',
        long = "webdir",
        env = "JELLYFIN_WEB_DIR",
        default_value = "crates/jf-web/dist"
    )]
    pub web_dir: PathBuf,
    /// Cache folder (default: `<datadir>/cache`).
    #[arg(short = 'C', long = "cachedir", env = "JELLYFIN_CACHE_DIR")]
    pub cache_dir: Option<PathBuf>,
    /// Configuration folder (default: `<datadir>/config`).
    #[arg(short = 'c', long = "configdir", env = "JELLYFIN_CONFIG_DIR")]
    pub config_dir: Option<PathBuf>,
    /// Log folder (default: `<datadir>/log`).
    #[arg(short = 'l', long = "logdir", env = "JELLYFIN_LOG_DIR")]
    pub log_dir: Option<PathBuf>,
    /// PostgreSQL connection URL.
    #[arg(long = "database-url", env = "DATABASE_URL", hide_env_values = true)]
    pub database_url: String,
    /// Listen address; default: all interfaces on the configured HTTP port.
    #[arg(long = "bind", env = "JF_BIND")]
    pub bind: Option<SocketAddr>,
}

impl StartupOptions {
    /// The data folder: `--datadir`, else `$XDG_DATA_HOME/jellyfin-rs`, else
    /// `$HOME/.local/share/jellyfin-rs`, else `./data`.
    #[must_use]
    pub fn data_dir(&self) -> PathBuf {
        if let Some(dir) = &self.data_dir {
            return dir.clone();
        }
        let base = env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")));
        base.map_or_else(|| PathBuf::from("data"), |base| base.join("jellyfin-rs"))
    }
}
