//! `StartupOptions`: command-line flags and environment variables, named as
//! Jellyfin's (`Jellyfin.Server/StartupOptions.cs`).

use std::env;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::Context;
use clap::Parser;
use jf_core::ServerPaths;
use jf_db::PoolOptions;
#[cfg(unix)]
use jf_server::UnixSocketSettings;
use jf_server::WebFolders;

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
    /// Our web client's site folder (its WASM package below `pkg/`),
    /// served under `/rs/web/`.
    #[arg(
        long = "web-site-dir",
        env = "JF_WEB_SITE_DIR",
        default_value = "crates/jf-web/site"
    )]
    pub web_site_dir: PathBuf,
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
    /// The address clients are told to use (`LocalAddress`), overriding
    /// every other choice (or `JELLYFIN_PublishedServerUrl`).
    #[arg(long = "published-server-url")]
    pub published_server_url: Option<String>,
    /// Name of the package this server was installed from.
    #[arg(long = "package-name")]
    pub package_name: Option<String>,
    /// The jellyfin-ffmpeg executable (else the `encoding` configuration's
    /// `EncoderAppPath`, else `ffmpeg` on `$PATH`).
    #[arg(long = "ffmpeg", env = "JELLYFIN_FFMPEG")]
    pub ffmpeg: Option<String>,
    /// Most PostgreSQL connections the server opens.
    #[arg(
        long = "database-max-connections",
        env = "JF_DATABASE_MAX_CONNECTIONS",
        default_value_t = 16
    )]
    pub database_max_connections: u32,
    /// Seconds a request waits for a free database connection before it
    /// fails.
    #[arg(
        long = "database-acquire-timeout",
        env = "JF_DATABASE_ACQUIRE_TIMEOUT",
        default_value_t = 5
    )]
    pub database_acquire_timeout: u64,
    /// Listen address; default: all interfaces on the configured HTTP port.
    #[arg(long = "bind", env = "JF_BIND")]
    pub bind: Option<SocketAddr>,
    /// Also listen on a Unix socket (or `JELLYFIN_kestrel__socket=true`).
    #[arg(long = "unix-socket")]
    pub unix_socket: bool,
    /// Socket path (or `JELLYFIN_kestrel__socketPath`); default:
    /// `$XDG_RUNTIME_DIR/jellyfin.sock`, else `<configdir>/jellyfin.sock`.
    #[arg(long = "unix-socket-path")]
    pub unix_socket_path: Option<PathBuf>,
    /// Octal socket file mode, e.g. 660 (or
    /// `JELLYFIN_kestrel__socketPermissions`).
    #[arg(long = "unix-socket-permissions")]
    pub unix_socket_permissions: Option<String>,
}

impl StartupOptions {
    /// The web clients' folders: `--webdir` for `/web/` (as resolved in
    /// `paths`), `--web-site-dir` for ours.
    pub fn web_folders(&self, paths: &ServerPaths) -> WebFolders {
        WebFolders {
            static_files: paths.web_dir.clone(),
            site: self.web_site_dir.clone(),
        }
    }

    /// `--published-server-url`, else Jellyfin's environment variable.
    #[must_use]
    pub fn published_server_url(&self) -> Option<String> {
        self.published_server_url
            .clone()
            .or_else(|| jellyfin_setting("PublishedServerUrl"))
    }

    /// The database pool limits.
    #[must_use]
    pub const fn pool_options(&self) -> PoolOptions {
        PoolOptions {
            max_connections: self.database_max_connections,
            acquire_timeout: Duration::from_secs(self.database_acquire_timeout),
        }
    }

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

/// A Jellyfin setting from the environment: `JELLYFIN_` + the key with `:`
/// written as `__`, matched ignoring ASCII case as .NET's configuration does.
fn jellyfin_setting(key: &str) -> Option<String> {
    let name = format!("JELLYFIN_{}", key.replace(':', "__"));
    env::vars_os().find_map(|(variable, value)| {
        let matches = variable
            .to_str()
            .is_some_and(|variable| variable.eq_ignore_ascii_case(&name));
        if matches {
            value.into_string().ok()
        } else {
            None
        }
    })
}

/// .NET `bool.Parse`: `true`/`false` in any case, surrounding spaces ignored.
fn parse_dotnet_bool(text: &str) -> Option<bool> {
    let text = text.trim();
    if text.eq_ignore_ascii_case("true") {
        Some(true)
    } else if text.eq_ignore_ascii_case("false") {
        Some(false)
    } else {
        None
    }
}

impl StartupOptions {
    /// The Unix socket settings when the socket is enabled; flags win over
    /// Jellyfin's environment variables.
    ///
    /// # Errors
    /// `kestrel:socket` is not a boolean or the permissions are not octal.
    #[cfg(unix)]
    pub fn unix_socket(&self) -> anyhow::Result<Option<UnixSocketSettings>> {
        let enabled = match jellyfin_setting("kestrel:socket") {
            _ if self.unix_socket => true,
            None => false,
            Some(text) => parse_dotnet_bool(&text)
                .with_context(|| format!("JELLYFIN_kestrel__socket is not a boolean: {text:?}"))?,
        };
        if !enabled {
            return Ok(None);
        }
        let path = self
            .unix_socket_path
            .clone()
            .or_else(|| jellyfin_setting("kestrel:socketPath").map(PathBuf::from));
        let mode = self
            .unix_socket_permissions
            .clone()
            .or_else(|| jellyfin_setting("kestrel:socketPermissions"))
            .filter(|text| !text.is_empty())
            .map(|text| UnixSocketSettings::parse_mode(&text))
            .transpose()
            .map_err(anyhow::Error::msg)?;
        Ok(Some(UnixSocketSettings { path, mode }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dotnet_booleans() {
        assert_eq!(parse_dotnet_bool(" True "), Some(true));
        assert_eq!(parse_dotnet_bool("FALSE"), Some(false));
        assert_eq!(parse_dotnet_bool("1"), None);
    }
}
