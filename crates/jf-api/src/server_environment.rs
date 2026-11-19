//! `ServerEnvironment`: what the server knows about how it was started.

use std::fs;

use jf_core::ServerPaths;
use tokio_util::sync::CancellationToken;

/// Startup facts reported by `/System/Info` and used for `LocalAddress`.
#[derive(Debug, Clone)]
pub struct ServerEnvironment {
    pub paths: ServerPaths,
    /// `--published-server-url` / `JELLYFIN_PublishedServerUrl`.
    pub published_server_url: Option<String>,
    /// `--package-name` (e.g. a distribution's package).
    pub package_name: Option<String>,
    /// .NET `Environment.MachineName`: the host name up to the first `.`.
    pub machine_name: String,
    /// Cancelled when the server begins to shut down.
    pub shutdown: CancellationToken,
}

impl ServerEnvironment {
    /// An environment for `paths` with no startup overrides.
    #[must_use]
    pub fn new(paths: ServerPaths, shutdown: CancellationToken) -> Self {
        Self {
            paths,
            published_server_url: None,
            package_name: None,
            machine_name: machine_name(),
            shutdown,
        }
    }

    /// An environment with Jellyfin's layout below `dir` (tests and tools).
    #[must_use]
    pub fn for_dir(dir: &std::path::Path) -> Self {
        let paths = ServerPaths::new(dir, None, None, None, &dir.join("web"));
        Self::new(paths, CancellationToken::new())
    }
}

/// The host name up to its first `.` (.NET `Environment.MachineName` on
/// Unix), from the kernel, else `/etc/hostname`, else `localhost`.
#[must_use]
pub fn machine_name() -> String {
    let name = ["/proc/sys/kernel/hostname", "/etc/hostname"]
        .into_iter()
        .find_map(|path| {
            let text = fs::read_to_string(path).ok()?;
            let name = text.trim().to_owned();
            (!name.is_empty()).then_some(name)
        })
        .unwrap_or_else(|| "localhost".to_owned());
    name.split('.').next().unwrap_or(&name).to_owned()
}
