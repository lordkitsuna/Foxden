//! `run_library_monitor`: real-time monitoring (Jellyfin's
//! `LibraryMonitor`). The media folders of libraries with
//! `EnableRealtimeMonitor` on are watched; a change (not a read, not a
//! path the built-in ignore patterns skip) starts a quiet period of
//! `LibraryMonitorDelay`, and when it ends the top-level folders that
//! changed (a series, movie or artist folder in a media folder) are
//! scanned (`request_folder_scan`; Jellyfin refreshes the changed
//! folder's parent): only they are walked, loaded and pruned, so an
//! *arr import does not rescan the library. A change to a media folder
//! itself or to a file directly in it scans its library whole (a refresh
//! that forces nothing), and lost events (an inotify queue overflow)
//! every watched library. The scan is incremental, so a changed NFO is
//! re-read and only changed media files are probed again. The watch list
//! follows library changes within a minute.

use std::collections::HashMap;
use std::collections::HashSet;
use std::io;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;

use foxden_core::ItemId;
use foxden_core::RefreshOptions;
use foxden_db::Database;
use notify::Event;
use notify::EventKind;
use notify::EventKindMask;
use notify::RecommendedWatcher;
use notify::RecursiveMode;
use notify::Watcher;
use notify::event::RemoveKind;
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
    // Not the opens and closes the default reports: every read of a file
    // (a scan's, a stream's) would be one, and none is a change.
    let config = notify::Config::default().with_event_kinds(EventKindMask::CORE);
    let watcher = match RecommendedWatcher::new(sender, config) {
        Ok(watcher) => watcher,
        Err(error) => {
            tracing::error!(%error, "file system monitoring is unavailable");
            return;
        }
    };
    // Added to on a blocking thread: watching a folder walks its tree.
    let watcher = Arc::new(Mutex::new(watcher));
    let mut watched: Watched = HashMap::new();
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
                std::mem::take(&mut changed).request(&scans, &watched).await;
            }
        }
    }
}

/// The watched media folders, each with the libraries holding it (two
/// libraries may share one).
type Watched = HashMap<PathBuf, Vec<ItemId>>;

/// What changed during a quiet period.
#[derive(Debug, Default)]
struct Changed {
    libraries: HashMap<ItemId, LibraryChange>,
    /// A change under no watched folder (a moved root): every library.
    unknown: bool,
    /// Events were lost (an inotify queue overflow): every watched
    /// library, whole.
    rescan: bool,
}

/// What changed in one library's media folders.
#[derive(Debug, Default)]
struct LibraryChange {
    /// A media folder itself changed: the library is scanned whole.
    whole: bool,
    /// Top-level folders with changes inside them.
    folders: HashSet<PathBuf>,
    /// Top-level entries that changed themselves: a folder is scanned as
    /// the others, a file directly in a media folder scans the library
    /// whole (told apart when the quiet period ends).
    entries: HashMap<PathBuf, EntryChange>,
}

/// How a top-level entry changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EntryChange {
    /// Removed, and it was a folder.
    RemovedFolder,
    Other,
}

impl Changed {
    fn add(&mut self, event: &Event, watched: &Watched) {
        if event.need_rescan() {
            self.rescan = true;
        }
        let removed_folder = matches!(event.kind, EventKind::Remove(RemoveKind::Folder));
        for path in &event.paths {
            let mut found = false;
            for (folder, libraries) in watched {
                let Ok(relative) = path.strip_prefix(folder) else {
                    continue;
                };
                found = true;
                for library in libraries {
                    let change = self.libraries.entry(*library).or_default();
                    change.add(folder, relative, removed_folder);
                }
            }
            self.unknown |= !found;
        }
    }

    async fn request(self, scans: &ScanCoordinator, watched: &Watched) {
        if self.unknown || (self.libraries.is_empty() && !self.rescan) {
            tracing::info!("media folders changed, scanning");
            scans.request_scan();
            return;
        }
        let mut whole: HashSet<ItemId> = HashSet::new();
        if self.rescan {
            tracing::info!("file system events were lost, scanning the monitored libraries");
            whole.extend(watched.values().flatten().copied());
        }
        let mut scoped = 0;
        for (library, change) in self.libraries {
            if whole.contains(&library) {
                continue;
            }
            match change.into_folders().await {
                Some(folders) => {
                    scoped += folders.len();
                    scans.request_folder_scan(library, folders);
                }
                None => {
                    whole.insert(library);
                }
            }
        }
        tracing::info!(
            libraries = whole.len(),
            folders = scoped,
            "media folders changed, scanning them"
        );
        for library in whole {
            scans.request_refresh(RefreshScope {
                root: library,
                options: RefreshOptions::default(),
            });
        }
    }
}

impl LibraryChange {
    /// Notes a change at `relative` below the media folder `folder`.
    fn add(&mut self, folder: &Path, relative: &Path, removed_folder: bool) {
        let mut components = relative.components();
        match (components.next(), components.next()) {
            (None, _) => self.whole = true,
            (Some(top), Some(_)) => {
                self.folders.insert(folder.join(top));
            }
            (Some(top), None) => {
                let entry = self
                    .entries
                    .entry(folder.join(top))
                    .or_insert(EntryChange::Other);
                if removed_folder {
                    *entry = EntryChange::RemovedFolder;
                }
            }
        }
    }

    /// The top-level folders to scan; none when the library is scanned
    /// whole (a media folder changed, or a file directly in one).
    async fn into_folders(self) -> Option<Vec<PathBuf>> {
        if self.whole {
            return None;
        }
        let mut folders = self.folders;
        for (path, change) in self.entries {
            match tokio::fs::metadata(&path).await {
                Ok(metadata) if metadata.is_dir() => {}
                Err(error)
                    if error.kind() == io::ErrorKind::NotFound
                        && change == EntryChange::RemovedFolder => {}
                // A file, or something gone that may have been one.
                _ => return None,
            }
            folders.insert(path);
        }
        Some(folders.into_iter().collect())
    }
}

/// A change worth a rescan: lost events, or not a read and on a path not
/// skipped by the built-in ignore patterns.
fn is_relevant(event: &Event) -> bool {
    event.need_rescan()
        || (!matches!(event.kind, EventKind::Access(_))
            && event
                .paths
                .iter()
                .any(|path| !crate::ignore::is_ignored_path(&path.to_string_lossy())))
}

/// Watches the media folders of monitored libraries and stops watching
/// the others; `watched` maps each folder to its libraries.
async fn update_watches(
    database: &Database,
    watcher: &Arc<Mutex<RecommendedWatcher>>,
    watched: &mut Watched,
) {
    let libraries = match database.libraries().shared().await {
        Ok(libraries) => libraries,
        Err(error) => {
            tracing::warn!(%error, "cannot read the libraries to monitor");
            return;
        }
    };
    let mut wanted: Watched = HashMap::new();
    for library in libraries
        .iter()
        .filter(|library| library.options.enable_realtime_monitor)
    {
        for info in &library.options.path_infos {
            let holding = wanted.entry(PathBuf::from(&info.path)).or_default();
            if !holding.contains(&library.id) {
                holding.push(library.id);
            }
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
    use std::path::Path;
    use std::path::PathBuf;

    use foxden_core::ItemId;
    use notify::Event;
    use notify::EventKind;
    use notify::event::AccessKind;
    use notify::event::Flag;
    use notify::event::RemoveKind;

    use super::Changed;
    use super::EntryChange;

    #[test]
    fn changes_name_the_libraries_holding_them() {
        let movies = ItemId::from_uuid(uuid::Uuid::from_u128(1));
        let shows = ItemId::from_uuid(uuid::Uuid::from_u128(2));
        let watched = HashMap::from([
            (PathBuf::from("/media/movies"), vec![movies]),
            (PathBuf::from("/media/shows"), vec![shows]),
        ]);
        let mut changed = Changed::default();
        let created = |path: &str| Event::new(EventKind::Any).add_path(PathBuf::from(path));
        changed.add(&created("/media/movies/A (2000)/A.mkv"), &watched);
        assert_eq!(changed.libraries.len(), 1);
        assert!(changed.libraries.contains_key(&movies));
        assert!(!changed.unknown);
        changed.add(&created("/media/movies-old/B.mkv"), &watched);
        assert!(changed.unknown, "a sibling folder is not the library's");
    }

    #[test]
    fn changes_name_the_top_level_folders_holding_them() {
        let shows = ItemId::from_uuid(uuid::Uuid::from_u128(2));
        let watched = HashMap::from([(PathBuf::from("/media/shows"), vec![shows])]);
        let mut changed = Changed::default();
        let event = |kind: EventKind, path: &str| Event::new(kind).add_path(PathBuf::from(path));
        changed.add(
            &event(EventKind::Any, "/media/shows/Alpha/Season 01/E01.mkv"),
            &watched,
        );
        changed.add(
            &event(EventKind::Any, "/media/shows/Alpha/tvshow.nfo"),
            &watched,
        );
        changed.add(
            &event(EventKind::Remove(RemoveKind::Folder), "/media/shows/Bravo"),
            &watched,
        );
        changed.add(&event(EventKind::Any, "/media/shows/loose.mkv"), &watched);
        let change = &changed.libraries[&shows];
        assert!(!change.whole, "no media folder changed itself");
        assert!(
            change.folders.len() == 1 && change.folders.contains(Path::new("/media/shows/Alpha")),
            "one folder for changes at any depth: {:?}",
            change.folders
        );
        assert_eq!(
            change.entries.get(Path::new("/media/shows/Bravo")),
            Some(&EntryChange::RemovedFolder)
        );
        assert_eq!(
            change.entries.get(Path::new("/media/shows/loose.mkv")),
            Some(&EntryChange::Other)
        );
        changed.add(&event(EventKind::Any, "/media/shows"), &watched);
        assert!(changed.libraries[&shows].whole, "the media folder itself");
        assert!(!changed.rescan);
    }

    #[test]
    fn a_shared_media_folder_changes_every_library_holding_it() {
        let movies = ItemId::from_uuid(uuid::Uuid::from_u128(1));
        let mixed = ItemId::from_uuid(uuid::Uuid::from_u128(3));
        let watched = HashMap::from([(PathBuf::from("/media/movies"), vec![movies, mixed])]);
        let mut changed = Changed::default();
        changed.add(
            &Event::new(EventKind::Any).add_path(PathBuf::from("/media/movies/A (2000)/A.mkv")),
            &watched,
        );
        for library in [movies, mixed] {
            assert!(
                changed.libraries[&library]
                    .folders
                    .contains(Path::new("/media/movies/A (2000)")),
                "{library:?} scans the folder"
            );
        }
    }

    #[test]
    fn lost_events_are_relevant_and_rescan() {
        let lost = Event::new(EventKind::Other).set_flag(Flag::Rescan);
        assert!(super::is_relevant(&lost), "an overflow has no paths");
        let mut changed = Changed::default();
        changed.add(&lost, &HashMap::new());
        assert!(changed.rescan, "every watched library");
        assert!(!changed.unknown, "no path under no folder");
        let read = Event::new(EventKind::Access(AccessKind::Any))
            .add_path(PathBuf::from("/media/shows/Alpha/E01.mkv"));
        assert!(!super::is_relevant(&read), "reads are not changes");
    }

    #[tokio::test]
    async fn a_top_level_file_scans_the_library_whole() {
        let dir = tempfile::tempdir().expect("temp dir");
        let media = dir.path().join("shows");
        std::fs::create_dir_all(media.join("Alpha")).expect("folder");
        std::fs::write(media.join("loose.mkv"), "x").expect("file");
        let library = ItemId::from_uuid(uuid::Uuid::from_u128(2));
        let watched = HashMap::from([(media.clone(), vec![library])]);
        let event = |kind: EventKind, path: &Path| Event::new(kind).add_path(path.to_path_buf());
        let mut folders = Changed::default();
        folders.add(&event(EventKind::Any, &media.join("Alpha")), &watched);
        folders.add(
            &event(EventKind::Remove(RemoveKind::Folder), &media.join("Gone")),
            &watched,
        );
        let change = folders.libraries.remove(&library).expect("changed");
        let mut found = change.into_folders().await.expect("folders");
        found.sort();
        assert_eq!(found, [media.join("Alpha"), media.join("Gone")]);
        let mut file = Changed::default();
        file.add(&event(EventKind::Any, &media.join("loose.mkv")), &watched);
        let change = file.libraries.remove(&library).expect("changed");
        assert_eq!(change.into_folders().await, None, "the whole library");
        let mut gone = Changed::default();
        gone.add(
            &event(EventKind::Remove(RemoveKind::File), &media.join("old.mkv")),
            &watched,
        );
        let change = gone.libraries.remove(&library).expect("changed");
        assert_eq!(change.into_folders().await, None, "a removed file");
    }
}
