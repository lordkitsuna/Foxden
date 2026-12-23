//! `ScanCoordinator`: runs library scans, on an interval (Jellyfin's
//! "Scan media library" task, every 12 hours by default) and on request,
//! and tracks each library's refresh state. One scan runs at a time; it
//! scans its libraries side by side (up to `ScanConfig.parallelism` at
//! once, each as its own task) within one shared budget of file
//! operations (`IoPermits`).
//!
//! A request made while a scan runs is served by the next scan, so a
//! change seen mid-scan is never lost. A scan woken only by metadata
//! refreshes covers just the libraries holding the refreshed items.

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
use foxden_core::PathCase;
use foxden_core::TrickplayStore;
use foxden_db::Database;
use tokio::sync::watch;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use crate::IoPermits;
use crate::LibraryError;
use crate::RowLibrarySettings;
use crate::build::ChapterSettings;
use crate::build::ContentTypeOverride;
use crate::build::LocalMetadataProvider;
use crate::build::ProbeHook;
use crate::build::RefreshScope;
use crate::build::SortSettings;
use crate::scan;
use crate::scan::ByNameSettings;
use crate::scan::ChangeHook;
use crate::scan::ProgressHook;
use crate::scan::ScanProgress;
use crate::scan::ScanReport;
use crate::scan::ScanSettings;

/// The server settings a scan reads, fetched afresh for every scan.
#[derive(Debug, Clone)]
pub struct ScanConfig {
    pub data_dir: PathBuf,
    /// The cache folder.
    pub cache_dir: PathBuf,
    /// The server's trickplay folder (ADR 0071).
    pub trickplay: TrickplayStore,
    /// `EnableCaseSensitiveItemIds`.
    pub item_path_case: PathCase,
    /// `EnableNormalizedItemByNameIds`.
    pub person_path_case: PathCase,
    pub sort: SortSettings,
    /// File operations (folders listed, NFOs read, files probed) at once,
    /// shared by the libraries being scanned; also the most libraries
    /// scanned at once (`LibraryScanFanoutConcurrency`).
    pub parallelism: usize,
    /// The server's `MetadataCountryCode`.
    pub metadata_country_code: String,
    /// The server's `PreferredMetadataLanguage`.
    pub metadata_language: String,
    /// The server's `DummyChapterDuration` and `UICulture`.
    pub chapters: ChapterSettings,
    /// Run on each probed media file (the server's subtitle extraction).
    pub probe_hook: Option<ProbeHook>,
    /// Told what each library scan changed (the server's notifications).
    pub change_hook: Option<ChangeHook>,
    /// Told how each library scan is getting on.
    pub progress_hook: Option<ProgressHook>,
    /// The local metadata providers (the NFO readers by default).
    pub local_providers: Vec<Arc<dyn LocalMetadataProvider>>,
    /// Folders whose content type was set (`ContentTypes`).
    pub content_types: Vec<ContentTypeOverride>,
    /// Disc folders number the discs of badly tagged albums (P23.8q).
    pub disc_folders: bool,
}

impl ScanConfig {
    /// The settings of a scan starting now, within `permits`.
    fn settings<'a>(&'a self, permits: &'a IoPermits) -> ScanSettings<'a> {
        ScanSettings {
            data_dir: &self.data_dir,
            cache_dir: &self.cache_dir,
            trickplay: &self.trickplay,
            item_path_case: self.item_path_case,
            person_path_case: self.person_path_case,
            sort: &self.sort,
            permits,
            now: Utc::now(),
            metadata_country_code: &self.metadata_country_code,
            metadata_language: &self.metadata_language,
            chapters: &self.chapters,
            probe_hook: self.probe_hook.as_ref(),
            local_providers: &self.local_providers,
            content_types: &self.content_types,
            refresh: &[],
            disc_folders: self.disc_folders,
        }
    }
}

/// Where the coordinator gets its settings.
pub type ScanConfigSource = Arc<dyn Fn() -> ScanConfig + Send + Sync>;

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
struct Progress {
    queued: HashSet<ItemId>,
    active: HashMap<ItemId, f64>,
    /// Libraries in the running scan, and how many of them are done.
    total: usize,
    finished: usize,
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
        if !full && refreshes.is_empty() {
            return Ok(());
        }
        let mut libraries = self.database.libraries().shared().await?;
        if !full && let Some(held) = self.holding_libraries(&libraries, &refreshes).await? {
            libraries.retain(|library| held.contains(&library.id));
        }
        let started = Instant::now();
        let library_count = libraries.len();
        scan::remove_deleted_libraries(&self.database).await?;
        {
            let mut progress = self.lock();
            progress.queued = libraries.iter().map(|library| library.id).collect();
            progress.total = libraries.len();
            progress.finished = 0;
        }
        let changed = self
            .scan_libraries(&config, libraries, refreshes.into())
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
    /// task, sharing one budget of file operations; whether any changed
    /// (or failed, which may have changed some).
    async fn scan_libraries(
        &self,
        config: &Arc<ScanConfig>,
        libraries: Vec<Library>,
        refreshes: Arc<[RefreshScope]>,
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
                let scan = LibraryScan {
                    database: self.database.clone(),
                    config: Arc::clone(config),
                    library,
                    refreshes: Arc::clone(&refreshes),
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

/// One line per library scan: what it found and how fast.
fn log_library_scan(name: &str, done: &ScanReport, elapsed: Duration) {
    let seconds = elapsed.as_secs_f64();
    let files = f64::from(u32::try_from(done.files).unwrap_or(u32::MAX));
    let rate = if seconds > 0.0 {
        files / seconds
    } else {
        files
    };
    tracing::info!(
        library = %name,
        files = done.files,
        probed = done.probed,
        items = done.items,
        rows_written = done.rows_written,
        removed = done.removed,
        seconds = format_args!("{seconds:.2}"),
        files_per_second = format_args!("{rate:.0}"),
        "Scanned library {name}: {} files ({} probed) in {seconds:.2} s",
        done.files,
        done.probed,
    );
}

/// Sleeps for `interval`, or forever without one.
async fn sleep_or_never(interval: Option<Duration>) {
    match interval {
        Some(interval) => tokio::time::sleep(interval).await,
        None => std::future::pending().await,
    }
}

fn lock_progress(progress: &Mutex<Progress>) -> MutexGuard<'_, Progress> {
    progress.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One library's scan, run as its own task.
struct LibraryScan {
    database: Database,
    config: Arc<ScanConfig>,
    library: Library,
    refreshes: Arc<[RefreshScope]>,
    permits: IoPermits,
    progress: Arc<Mutex<Progress>>,
}

impl LibraryScan {
    /// Scans the library; whether anything in it changed (or the scan
    /// failed part way).
    async fn run(self) -> bool {
        let id = self.library.id;
        {
            let mut progress = lock_progress(&self.progress);
            progress.queued.remove(&id);
            progress.active.insert(id, 0.0);
        }
        let tell = |step: ScanProgress| {
            if let Some(hook) = &self.config.progress_hook {
                hook.run(step);
            }
        };
        tell(ScanProgress::Started { library: id });
        let mut settings = self.config.settings(&self.permits);
        settings.refresh = &self.refreshes;
        let report = |share: f64| {
            lock_progress(&self.progress).active.insert(id, share);
            tell(ScanProgress::Advanced {
                library: id,
                percent: share,
            });
        };
        let started = Instant::now();
        let result = scan::scan_library(&self.database, &self.library, &settings, &report).await;
        let elapsed = started.elapsed();
        {
            let mut progress = lock_progress(&self.progress);
            progress.active.remove(&id);
            progress.finished += 1;
        }
        tell(ScanProgress::Completed { library: id });
        let name = &self.library.name;
        match result {
            Ok(done) => {
                log_library_scan(name, &done, elapsed);
                if let Some(hook) = &self.config.change_hook
                    && !done.changes.is_empty()
                {
                    hook.run(&done.changes);
                }
                done.rows_written > 0 || done.removed > 0 || !done.changes.is_empty()
            }
            Err(error) => {
                tracing::error!(
                    library = %name,
                    %error,
                    seconds = elapsed.as_secs_f64(),
                    "library scan failed"
                );
                true
            }
        }
    }
}
