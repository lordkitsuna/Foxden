//! `ServerEnvironment`: what the server knows about how it was started.

use std::fs;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;

use foxden_core::ServerPaths;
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
    /// .NET `Environment.UserName`: the account the server runs as.
    pub account_name: Option<String>,
    /// The TCP port the server listens on, which `LocalAddress` reports
    /// (`--bind` may differ from the configured HTTP port); `None`: the
    /// configured port.
    pub listen_port: Option<u16>,
    /// Cancelled when the server begins to shut down.
    pub shutdown: CancellationToken,
    /// Set by `/System/Restart`: start again after shutting down.
    restart: Arc<AtomicBool>,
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
            account_name: account_name(),
            listen_port: None,
            shutdown,
            restart: Arc::default(),
        }
    }

    /// `SystemManager.Restart`/`Shutdown`: stop after 100 ms, restarting
    /// afterwards when `restart`.
    pub fn stop(&self, restart: bool) {
        if restart {
            self.restart.store(true, Ordering::SeqCst);
        }
        let shutdown = self.shutdown.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            shutdown.cancel();
        });
    }

    /// Whether a restart was requested.
    #[must_use]
    pub fn restart_requested(&self) -> bool {
        self.restart.load(Ordering::SeqCst)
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

/// The account the process runs as (.NET `Environment.UserName` on Unix):
/// the `/etc/passwd` entry of the real uid from `/proc/self/status`, else
/// `$USER`.
#[must_use]
pub fn account_name() -> Option<String> {
    let uid = fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|status| {
            status
                .lines()
                .find_map(|line| line.strip_prefix("Uid:"))
                .and_then(|ids| ids.split_whitespace().next().map(str::to_owned))
        });
    let from_passwd = uid.and_then(|uid| {
        let passwd = fs::read_to_string("/etc/passwd").ok()?;
        passwd.lines().find_map(|line| {
            let mut fields = line.split(':');
            let name = fields.next()?;
            let id = fields.nth(1)?;
            (id == uid).then(|| name.to_owned())
        })
    });
    from_passwd.or_else(|| std::env::var("USER").ok().filter(|name| !name.is_empty()))
}
