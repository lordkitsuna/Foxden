//! `ScanCoordinator`: runs library scans, on an interval (Jellyfin's
//! "Scan media library" task, every 12 hours by default) and on request,
//! and tracks each library's refresh state. One scan runs at a time; it
//! scans its libraries side by side (up to `ScanConfig.parallelism` at
//! once, each as its own task) within one shared budget of file
//! operations (`IoPermits`).
//!
//! A request made while a scan runs is served by the next scan, so a
//! change seen mid-scan is never lost. A scan woken only by metadata
//! refreshes covers just the libraries holding the refreshed items; one
//! woken only by folder scans (the library monitor's) just the folders
//! asked for, unless a refresh or a full scan covers their library.

use std::collections::HashMap;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::PoisonError;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::Instant;

use chrono::Utc;
use foxden_core::ItemId;
use foxden_core::Library;
use foxden_db::Database;
use tokio::sync::watch;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use crate::IoPermits;
use crate::LibraryError;
use crate::RowLibrarySettings;
use crate::build::RefreshScope;
use crate::scan;
use crate::scan::ByNameSettings;
use crate::scan::library_scan_task::LibraryScanTask;
use crate::scan::scan_config::ScanConfig;
use crate::scan::scan_config::ScanConfigSource;

/// A library's refresh state (`VirtualFolderInfo.RefreshStatus`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RefreshState {
    Idle,
    /// Waiting for its turn in the running scan.
    Queued,
    /// Being scanned; percent done.
    Active(f64),
}

/// Which libraries the running scan has left, and the active one's share.
#[derive(Debug, Default)]
pub(crate) struct Progress {
    pub(crate) queued: HashSet<ItemId>,
    pub(crate) active: HashMap<ItemId, f64>,
    /// Libraries in the running scan, and how many of them are done.
    pub(crate) total: usize,
    pub(crate) finished: usize,
}

/// Serialises library scans.
pub struct ScanCoordinator {
    database: Database,
    config: ScanConfigSource,
    /// Requests made so far (a counter).
    requested: watch::Sender<u64>,
    /// The highest request a finished scan served.
    completed: watch::Sender<u64>,
    /// Shared with the running library scans.
    progress: Arc<Mutex<Progress>>,
    /// Metadata refreshes the next scan runs.
    refreshes: Mutex<Vec<RefreshScope>>,
    /// Top-level folders the next scan covers, by library.
    folder_scans: Mutex<HashMap<ItemId, HashSet<PathBuf>>>,
    /// Whether a full scan was asked for since the last one started.
    full_scan: AtomicBool,
    /// Full scans finished without error (a counter).
    full_scans: watch::Sender<u64>,
}

impl std::fmt::Debug for ScanCoordinator {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ScanCoordinator")
            .finish_non_exhaustive()
    }
}

impl ScanCoordinator {
    /// A coordinator scanning `database` with settings from `config`.
    #[must_use]
    pub fn new(database: Database, config: ScanConfigSource) -> Self {
        Self {
            database,
            config,
            requested: watch::Sender::new(0),
            completed: watch::Sender::new(0),
            progress: Arc::new(Mutex::new(Progress::default())),
            refreshes: Mutex::new(Vec::new()),
            folder_scans: Mutex::new(HashMap::new()),
            full_scan: AtomicBool::new(false),
            full_scans: watch::Sender::new(0),
        }
    }

    /// Asks for a full scan soon; returns the request's number.
    pub fn request_scan(&self) -> u64 {
        self.full_scan.store(true, Ordering::SeqCst);
        self.next_ticket()
    }

    /// Whether a full scan was asked for and has not started yet.
    #[must_use]
    pub fn is_scan_requested(&self) -> bool {
        self.full_scan.load(Ordering::SeqCst)
    }

    /// Wakes the scan loop; the request's number.
    fn next_ticket(&self) -> u64 {
        let mut ticket = 0;
        self.requested.send_modify(|count| {
            *count += 1;
            ticket = *count;
        });
        ticket
    }

    /// Asks for a full scan and waits until one that started after the
    /// request has finished (`POST /Library/Refresh`).
    pub async fn scan_and_wait(&self) {
        let ticket = self.request_scan();
        self.wait_for(ticket).await;
    }

    /// Asks for a metadata refresh of an item and the items below it,
    /// run by a scan of the library holding it (every library for the
    /// root, a user root or an item not found); returns the request's
    /// number (`POST /Items/{itemId}/Refresh` answers at once).
    pub fn request_refresh(&self, scope: RefreshScope) -> u64 {
        self.refreshes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(scope);
        self.next_ticket()
    }

    /// Asks for a scan of some top-level folders of a library's media
    /// folders (the series, movie or artist folders the library monitor
    /// saw change): only they are walked, and only their items loaded and
    /// removed when gone; a library of a type whose top-level folders may
    /// not hold their items whole is scanned whole. Returns the request's
    /// number.
    pub fn request_folder_scan(&self, library: ItemId, folders: Vec<PathBuf>) -> u64 {
        self.folder_scans
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(library)
            .or_default()
            .extend(folders);
        self.next_ticket()
    }

    /// `request_folder_scan`, then waits until the scan that ran it
    /// finished.
    pub async fn scan_folders_and_wait(&self, library: ItemId, folders: Vec<PathBuf>) {
        let ticket = self.request_folder_scan(library, folders);
        self.wait_for(ticket).await;
    }

    /// The refreshes waiting for the next scan, oldest first.
    #[must_use]
    pub fn queued_refreshes(&self) -> Vec<RefreshScope> {
        self.refreshes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// `request_refresh`, then waits until the scan that ran it finished.
    pub async fn refresh_and_wait(&self, scope: RefreshScope) {
        let ticket = self.request_refresh(scope);
        self.wait_for(ticket).await;
    }

    /// Waits until a scan serving request `ticket` has finished.
    async fn wait_for(&self, ticket: u64) {
        let mut completed = self.completed.subscribe();
        // The sender lives as long as `self`, so waiting cannot fail.
        let _ = completed.wait_for(|done| *done >= ticket).await;
    }

    /// Counts full scans as they finish without error; the server runs its
    /// post-scan tasks on each (Jellyfin's `ILibraryPostScanTask`).
    pub fn subscribe_full_scans(&self) -> watch::Receiver<u64> {
        self.full_scans.subscribe()
    }

    /// The refresh state of a library.
    #[must_use]
    pub fn refresh_state(&self, library: ItemId) -> RefreshState {
        let progress = self.progress.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(share) = progress.active.get(&library) {
            RefreshState::Active(*share)
        } else if progress.queued.contains(&library) {
            RefreshState::Queued
        } else {
            RefreshState::Idle
        }
    }

    /// The running scan's share done, 0 to 100, over all its libraries;
    /// none when no scan runs.
    #[must_use]
    pub fn scan_progress(&self) -> Option<f64> {
        let progress = self.lock();
        if progress.total == 0 {
            return None;
        }
        let active: f64 = progress.active.values().sum();
        let done = f64::from(u32::try_from(progress.finished).unwrap_or(u32::MAX)) * 100.0;
        let total = f64::from(u32::try_from(progress.total).unwrap_or(u32::MAX));
        Some(((done + active) / total).min(100.0))
    }

    /// Scans on requests, and every `interval` if given (the server's
    /// scheduled task schedules full scans instead), until `shutdown`.
    pub async fn run(&self, interval: Option<Duration>, shutdown: CancellationToken) {
        let mut requests = self.requested.subscribe();
        loop {
            // A request made before this loop subscribed (or during the
            // last scan) is still pending: serve it at once.
            let pending = *requests.borrow() > *self.completed.borrow();
            let mut timer_fired = false;
            if !pending {
                tokio::select! {
                () = shutdown.cancelled() => return,
                () = sleep_or_never(interval) => timer_fired = true,
                changed = requests.changed() => {
                    if changed.is_err() {
                        return;
                    }
                }
                }
            }
            if shutdown.is_cancelled() {
                return;
            }
            let ticket = *requests.borrow_and_update();
            let full = self.full_scan.swap(false, Ordering::SeqCst) || timer_fired;
            match self.scan_all(full).await {
                Ok(()) if full => {
                    self.full_scans.send_modify(|count| *count += 1);
                }
                Ok(()) => {}
                Err(error) => tracing::error!(%error, "library scan failed"),
            }
            self.completed
                .send_modify(|done| *done = (*done).max(ticket));
        }
    }

    /// Probes one item's file and sidecars again and saves its rows (after
    /// a subtitle upload or delete); `false` when it has no file.
    ///
    /// # Errors
    /// A query fails.
    pub async fn refresh_item_media(&self, id: ItemId) -> Result<bool, LibraryError> {
        let config = (self.config)();
        let permits = IoPermits::new(config.parallelism);
        scan::refresh_item_media(&self.database, id, &config.settings(&permits)).await
    }

    /// Removes deleted libraries' items, scans every library, then brings
    /// the by-name items (genres, studios, people, artists) up to date and
    /// collections and playlists in line with their items.
    async fn scan_all(&self, full: bool) -> Result<(), LibraryError> {
        let config = Arc::new((self.config)());
        let refreshes = std::mem::take(
            &mut *self
                .refreshes
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        let mut folder_scans = std::mem::take(
            &mut *self
                .folder_scans
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        if !full && refreshes.is_empty() && folder_scans.is_empty() {
            return Ok(());
        }
        let started = Instant::now();
        let libraries = match self.plan(full, &refreshes, &mut folder_scans).await {
            Ok(libraries) => libraries,
            Err(error) => {
                // Nothing was scanned: the next scan serves these requests
                // (a library monitor's would otherwise wait for the next
                // full scan).
                self.restore(full, refreshes, folder_scans);
                return Err(error);
            }
        };
        let library_count = libraries.len();
        {
            let mut progress = self.lock();
            progress.queued = libraries.iter().map(|library| library.id).collect();
            progress.total = libraries.len();
            progress.finished = 0;
        }
        let refreshes: Arc<[RefreshScope]> = refreshes.into();
        let changed = self
            .scan_libraries(&config, libraries, refreshes, folder_scans)
            .await;
        {
            let mut progress = self.lock();
            progress.queued.clear();
            progress.total = 0;
            progress.finished = 0;
        }
        // A refresh that changed nothing (the library monitor's, often)
        // leaves what the passes derive from the items as it was.
        if full || changed {
            self.after_scans(&config).await;
        } else {
            tracing::debug!("nothing changed: the after-scan passes are skipped");
        }
        let seconds = started.elapsed().as_secs_f64();
        tracing::info!(
            libraries = library_count,
            seconds = format_args!("{seconds:.2}"),
            "Library scan finished: {library_count} libraries in {seconds:.2} s"
        );
        Ok(())
    }

    /// The libraries a scan covers, with `folder_scans` cut to those
    /// scanned by folder: every library on a full scan or a refresh of
    /// the root, else those holding the refreshed items (scanned whole)
    /// and those with folder scans. Deleted libraries' items go first.
    async fn plan(
        &self,
        full: bool,
        refreshes: &[RefreshScope],
        folder_scans: &mut HashMap<ItemId, HashSet<PathBuf>>,
    ) -> Result<Vec<Library>, LibraryError> {
        let mut libraries = self.database.libraries().shared().await?;
        let whole = if full {
            None
        } else {
            self.holding_libraries(&libraries, refreshes).await?
        };
        match &whole {
            None => folder_scans.clear(),
            Some(held) => {
                libraries.retain(|library| {
                    held.contains(&library.id) || folder_scans.contains_key(&library.id)
                });
                folder_scans.retain(|library, _| !held.contains(library));
            }
        }
        scan::remove_deleted_libraries(&self.database).await?;
        Ok(libraries)
    }

    /// Puts the requests of a scan that failed before scanning back,
    /// ahead of those made since.
    fn restore(
        &self,
        full: bool,
        refreshes: Vec<RefreshScope>,
        folder_scans: HashMap<ItemId, HashSet<PathBuf>>,
    ) {
        if full {
            self.full_scan.store(true, Ordering::SeqCst);
        }
        {
            let mut queued = self
                .refreshes
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let newer = std::mem::replace(&mut *queued, refreshes);
            queued.extend(newer);
        }
        let mut queued = self
            .folder_scans
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for (library, folders) in folder_scans {
            queued.entry(library).or_default().extend(folders);
        }
    }

    /// Brings the by-name items (genres, studios, people, artists) up to
    /// date, gathers automatic collections, then brings collections and
    /// playlists in line with their items.
    async fn after_scans(&self, config: &ScanConfig) {
        let by_name = ByNameSettings {
            data_dir: &config.data_dir,
            path_case: config.person_path_case,
            sort: &config.sort,
            now: Utc::now(),
        };
        let by_name_started = Instant::now();
        match scan::refresh_by_name_items(&self.database, &by_name).await {
            Ok(done) => tracing::info!(
                ?done,
                seconds = format_args!("{:.2}", by_name_started.elapsed().as_secs_f64()),
                "by-name items refreshed"
            ),
            Err(error) => tracing::error!(%error, "by-name item refresh failed"),
        }
        let collections = RowLibrarySettings {
            data_dir: &config.data_dir,
            path_case: config.item_path_case,
            sort: &config.sort,
            now: Utc::now(),
        };
        let country = &config.metadata_country_code;
        match scan::link_playlist_files(&self.database).await {
            Ok(changed) => tracing::debug!(changed, "playlist files linked"),
            Err(error) => tracing::error!(%error, "linking playlist files failed"),
        }
        match scan::gather_collections(&self.database, &collections, country).await {
            Ok(changed) => tracing::debug!(changed, "automatic collections gathered"),
            Err(error) => tracing::error!(%error, "gathering automatic collections failed"),
        }
        match scan::refresh_linked_folders(&self.database, &config.metadata_country_code).await {
            Ok(changed) => tracing::debug!(
                changed,
                "collections and playlists refreshed from their items"
            ),
            Err(error) => tracing::error!(%error, "collection and playlist refresh failed"),
        }
        match scan::refresh_dynamic_images(&self.database, &config.data_dir).await {
            Ok(changed) => tracing::debug!(changed, "collection, playlist and genre images"),
            Err(error) => tracing::error!(%error, "making collection and playlist images failed"),
        }
    }

    /// The libraries holding the refreshed items; none (meaning all) when
    /// one is the root, a user root or not found.
    async fn holding_libraries(
        &self,
        libraries: &[Library],
        refreshes: &[RefreshScope],
    ) -> Result<Option<HashSet<ItemId>>, LibraryError> {
        let mut held = HashSet::new();
        for refresh in refreshes {
            if libraries.iter().any(|library| library.id == refresh.root) {
                held.insert(refresh.root);
                continue;
            }
            let item = self.database.items().get(refresh.root).await?;
            let library = item.and_then(|item| item.links.top_parent_id);
            match library.filter(|id| libraries.iter().any(|library| library.id == *id)) {
                Some(id) => held.insert(id),
                None => return Ok(None),
            };
        }
        Ok(Some(held))
    }

    /// Scans `libraries`, up to `parallelism` at once, each as its own
    /// task, sharing one budget of file operations, those in
    /// `folder_scans` only in the folders given; whether any changed (or
    /// failed, which may have changed some).
    async fn scan_libraries(
        &self,
        config: &Arc<ScanConfig>,
        libraries: Vec<Library>,
        refreshes: Arc<[RefreshScope]>,
        mut folder_scans: HashMap<ItemId, HashSet<PathBuf>>,
    ) -> bool {
        let mut changed = false;
        let permits = IoPermits::new(config.parallelism);
        let at_once = config.parallelism.max(1);
        let mut waiting = libraries.into_iter();
        let mut running = JoinSet::new();
        loop {
            while running.len() < at_once
                && let Some(library) = waiting.next()
            {
                let folders: Option<Vec<PathBuf>> = folder_scans
                    .remove(&library.id)
                    .map(|folders| folders.into_iter().collect());
                let scan = LibraryScanTask {
                    database: self.database.clone(),
                    config: Arc::clone(config),
                    library,
                    refreshes: Arc::clone(&refreshes),
                    folders,
                    permits: permits.clone(),
                    progress: Arc::clone(&self.progress),
                };
                running.spawn(scan.run());
            }
            match running.join_next().await {
                Some(Ok(library_changed)) => changed |= library_changed,
                Some(Err(error)) => {
                    changed = true;
                    tracing::error!(%error, "a library scan task failed");
                }
                None => break,
            }
        }
        changed
    }

    fn lock(&self) -> MutexGuard<'_, Progress> {
        lock_progress(&self.progress)
    }
}

/// Sleeps for `interval`, or forever without one.
async fn sleep_or_never(interval: Option<Duration>) {
    match interval {
        Some(interval) => tokio::time::sleep(interval).await,
        None => std::future::pending().await,
    }
}

pub(crate) fn lock_progress(progress: &Mutex<Progress>) -> MutexGuard<'_, Progress> {
    progress.lock().unwrap_or_else(PoisonError::into_inner)
}
