//! `run_library_monitor`: real-time monitoring (Jellyfin's
//! `LibraryMonitor`). The media folders of libraries with
//! `EnableRealtimeMonitor` on are watched; a change (not a read, not a
//! path the built-in ignore patterns skip) starts a quiet period of
//! `LibraryMonitorDelay`, and when it ends the libraries whose folders
//! changed are scanned (a refresh of each that forces nothing; Jellyfin
//! refreshes the changed folder's parent). The scan is incremental, so a
//! changed NFO is re-read and only changed media files are probed again.
//! The watch list follows library changes within a minute.

use std::collections::HashMap;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;

use foxden_core::ItemId;
use foxden_core::RefreshOptions;
use foxden_db::Database;
use notify::Event;
use notify::EventKind;
use notify::RecommendedWatcher;
use notify::RecursiveMode;
use notify::Watcher;
use tokio::sync::mpsc;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::build::RefreshScope;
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
    let watcher = match RecommendedWatcher::new(sender, notify::Config::default()) {
        Ok(watcher) => watcher,
        Err(error) => {
            tracing::error!(%error, "file system monitoring is unavailable");
            return;
        }
    };
    // Added to on a blocking thread: watching a folder walks its tree.
    let watcher = Arc::new(Mutex::new(watcher));
    let mut watched: HashMap<PathBuf, ItemId> = HashMap::new();
    let mut changed = Changed::default();
    let mut deadline: Option<Instant> = None;
    let mut refresh = tokio::time::interval(settings.refresh);
    loop {
        let quiet_end = deadline.unwrap_or_else(|| Instant::now() + Duration::from_secs(86_400));
        tokio::select! {
            () = shutdown.cancelled() => return,
            _ = refresh.tick() => update_watches(&database, &watcher, &mut watched).await,
            event = events.recv() => match event {
                Some(Ok(event)) if is_relevant(&event) => {
                    changed.add(&event, &watched);
                    deadline = Some(Instant::now() + (settings.delay)());
                }
                Some(Ok(_)) => {}
                Some(Err(error)) => tracing::warn!(%error, "file system monitor error"),
                None => return,
            },
            () = tokio::time::sleep_until(quiet_end), if deadline.is_some() => {
                deadline = None;
                std::mem::take(&mut changed).request(&scans);
            }
        }
    }
}

/// The libraries changed during a quiet period.
#[derive(Debug, Default)]
struct Changed {
    libraries: HashSet<ItemId>,
    /// A change under no watched folder (a moved root): every library.
    unknown: bool,
}

impl Changed {
    fn add(&mut self, event: &Event, watched: &HashMap<PathBuf, ItemId>) {
        for path in &event.paths {
            let mut found = false;
            for (folder, library) in watched {
                if path.starts_with(folder) {
                    self.libraries.insert(*library);
                    found = true;
                }
            }
            self.unknown |= !found;
        }
    }

    fn request(self, scans: &ScanCoordinator) {
        if self.unknown || self.libraries.is_empty() {
            tracing::info!("media folders changed, scanning");
            scans.request_scan();
            return;
        }
        tracing::info!(
            libraries = self.libraries.len(),
            "media folders changed, scanning their libraries"
        );
        for library in self.libraries {
            scans.request_refresh(RefreshScope {
                root: library,
                options: RefreshOptions::default(),
            });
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
/// the others; `watched` maps each folder to its library.
async fn update_watches(
    database: &Database,
    watcher: &Arc<Mutex<RecommendedWatcher>>,
    watched: &mut HashMap<PathBuf, ItemId>,
) {
    let libraries = match database.libraries().shared().await {
        Ok(libraries) => libraries,
        Err(error) => {
            tracing::warn!(%error, "cannot read the libraries to monitor");
            return;
        }
    };
    let mut wanted: HashMap<PathBuf, ItemId> = HashMap::new();
    for library in libraries
        .iter()
        .filter(|library| library.options.enable_realtime_monitor)
    {
        for info in &library.options.path_infos {
            wanted.insert(PathBuf::from(&info.path), library.id);
        }
    }
    let gone: Vec<PathBuf> = watched
        .keys()
        .filter(|path| !wanted.contains_key(*path))
        .cloned()
        .collect();
    let new: Vec<PathBuf> = wanted
        .keys()
        .filter(|path| !watched.contains_key(*path))
        .cloned()
        .collect();
    if gone.is_empty() && new.is_empty() {
        *watched = wanted;
        return;
    }
    let watcher = Arc::clone(watcher);
    let added = tokio::task::spawn_blocking(move || {
        let mut watcher = watcher
            .lock()
            .expect("no code panics while holding the watcher");
        for path in &gone {
            if let Err(error) = watcher.unwatch(path) {
                tracing::debug!(folder = %path.display(), %error, "unwatch");
            }
        }
        let mut added = Vec::new();
        for path in new {
            match watcher.watch(&path, RecursiveMode::Recursive) {
                Ok(()) => added.push(path),
                Err(error) => {
                    tracing::warn!(folder = %path.display(), %error, "cannot watch media folder");
                }
            }
        }
        added
    })
    .await
    .unwrap_or_default();
    let added: HashSet<PathBuf> = added.into_iter().collect();
    wanted.retain(|path, _| watched.contains_key(path) || added.contains(path));
    *watched = wanted;
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::PathBuf;

    use foxden_core::ItemId;
    use notify::Event;
    use notify::EventKind;

    use super::Changed;

    #[test]
    fn changes_name_the_libraries_holding_them() {
        let movies = ItemId::from_uuid(uuid::Uuid::from_u128(1));
        let shows = ItemId::from_uuid(uuid::Uuid::from_u128(2));
        let watched = HashMap::from([
            (PathBuf::from("/media/movies"), movies),
            (PathBuf::from("/media/shows"), shows),
        ]);
        let mut changed = Changed::default();
        let created = |path: &str| Event::new(EventKind::Any).add_path(PathBuf::from(path));
        changed.add(&created("/media/movies/A (2000)/A.mkv"), &watched);
        assert_eq!(changed.libraries.len(), 1);
        assert!(changed.libraries.contains(&movies));
        assert!(!changed.unknown);
        changed.add(&created("/media/movies-old/B.mkv"), &watched);
        assert!(changed.unknown, "a sibling folder is not the library's");
    }
}
