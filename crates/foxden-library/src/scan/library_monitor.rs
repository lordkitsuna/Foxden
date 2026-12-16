//! `run_library_monitor`: real-time monitoring (Jellyfin's
//! `LibraryMonitor`). The media folders of libraries with
//! `EnableRealtimeMonitor` on are watched; a change (not a read, not a
//! path the built-in ignore patterns skip) starts a quiet period of
//! `LibraryMonitorDelay`, and when it ends a rescan is requested. The
//! scan is incremental, so a changed NFO is re-read and only changed media
//! files are probed again. The watch list follows library changes within
//! a minute.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use foxden_db::Database;
use notify::Event;
use notify::EventKind;
use notify::RecommendedWatcher;
use notify::RecursiveMode;
use notify::Watcher;
use tokio::sync::mpsc;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::scan::ScanCoordinator;

/// How the monitor runs.
#[derive(Clone)]
pub struct MonitorSettings {
    /// `LibraryMonitorDelay`, read when a quiet period starts.
    pub delay: Arc<dyn Fn() -> Duration + Send + Sync>,
    /// How often the watch list is checked against the libraries.
    pub refresh: Duration,
}

impl std::fmt::Debug for MonitorSettings {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("MonitorSettings")
            .field("refresh", &self.refresh)
            .finish_non_exhaustive()
    }
}

/// Watches media folders and requests rescans until `shutdown`.
pub async fn run_library_monitor(
    database: Database,
    scans: Arc<ScanCoordinator>,
    settings: MonitorSettings,
    shutdown: CancellationToken,
) {
    let (sender, mut events) = mpsc::unbounded_channel();
    let mut watcher = match RecommendedWatcher::new(sender, notify::Config::default()) {
        Ok(watcher) => watcher,
        Err(error) => {
            tracing::error!(%error, "file system monitoring is unavailable");
            return;
        }
    };
    let mut watched: HashSet<PathBuf> = HashSet::new();
    let mut deadline: Option<Instant> = None;
    let mut refresh = tokio::time::interval(settings.refresh);
    loop {
        let quiet_end = deadline.unwrap_or_else(|| Instant::now() + Duration::from_secs(86_400));
        tokio::select! {
            () = shutdown.cancelled() => return,
            _ = refresh.tick() => update_watches(&database, &mut watcher, &mut watched).await,
            event = events.recv() => match event {
                Some(Ok(event)) if is_relevant(&event) => {
                    deadline = Some(Instant::now() + (settings.delay)());
                }
                Some(Ok(_)) => {}
                Some(Err(error)) => tracing::warn!(%error, "file system monitor error"),
                None => return,
            },
            () = tokio::time::sleep_until(quiet_end), if deadline.is_some() => {
                deadline = None;
                tracing::info!("media folders changed, scanning");
                scans.request_scan();
            }
        }
    }
}

/// A change worth a rescan: not a read, and on a path not skipped by
/// the built-in ignore patterns.
fn is_relevant(event: &Event) -> bool {
    !matches!(event.kind, EventKind::Access(_))
        && event
            .paths
            .iter()
            .any(|path| !crate::ignore::is_ignored_path(&path.to_string_lossy()))
}

/// Watches the media folders of monitored libraries and stops watching
/// the others.
async fn update_watches(
    database: &Database,
    watcher: &mut RecommendedWatcher,
    watched: &mut HashSet<PathBuf>,
) {
    let libraries = match database.libraries().shared().await {
        Ok(libraries) => libraries,
        Err(error) => {
            tracing::warn!(%error, "cannot read the libraries to monitor");
            return;
        }
    };
    let wanted: HashSet<PathBuf> = libraries
        .iter()
        .filter(|library| library.options.enable_realtime_monitor)
        .flat_map(|library| library.options.path_infos.iter())
        .map(|info| PathBuf::from(&info.path))
        .collect();
    for path in watched.difference(&wanted) {
        if let Err(error) = watcher.unwatch(path) {
            tracing::debug!(folder = %path.display(), %error, "unwatch");
        }
    }
    watched.retain(|path| wanted.contains(path));
    for path in wanted {
        if watched.contains(&path) {
            continue;
        }
        match watcher.watch(&path, RecursiveMode::Recursive) {
            Ok(()) => {
                watched.insert(path);
            }
            Err(error) => {
                tracing::warn!(folder = %path.display(), %error, "cannot watch media folder")
            }
        }
    }
}
