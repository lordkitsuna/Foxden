//! `ScanCoordinator`: runs full library scans one at a time, on an
//! interval (Jellyfin's "Scan media library" task, every 12 hours by
//! default) and on request, and tracks each library's refresh state.
//!
//! A request made while a scan runs is served by the next scan, so a
//! change seen mid-scan is never lost. A scan woken only by metadata
//! refreshes covers just the libraries holding the refreshed items.

use std::collections::HashMap;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::time::Duration;

use chrono::Utc;
use jf_core::ItemId;
use jf_core::Library;
use jf_core::PathCase;
use jf_db::Database;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::LibraryError;
use crate::build::ContentTypeOverride;
use crate::build::LocalMetadataProvider;
use crate::build::ProbeHook;
use crate::build::RefreshScope;
use crate::build::SortSettings;
use crate::scan;
use crate::scan::ByNameSettings;
use crate::scan::ScanSettings;
use crate::walk::WalkOptions;

/// The server settings a scan reads, fetched afresh for every scan.
#[derive(Debug, Clone)]
pub struct ScanConfig {
    pub data_dir: PathBuf,
    /// The cache folder.
    pub cache_dir: PathBuf,
    /// `EnableCaseSensitiveItemIds`.
    pub item_path_case: PathCase,
    /// `EnableNormalizedItemByNameIds`.
    pub person_path_case: PathCase,
    pub sort: SortSettings,
    /// Folders read, NFOs read and files probed at once.
    pub parallelism: usize,
    /// The server's `MetadataCountryCode`.
    pub metadata_country_code: String,
    /// Run on each probed media file (the server's subtitle extraction).
    pub probe_hook: Option<ProbeHook>,
    /// The local metadata providers (`NfoProvider` alone by default).
    pub local_providers: Vec<Arc<dyn LocalMetadataProvider>>,
    /// Folders whose content type was set (`ContentTypes`).
    pub content_types: Vec<ContentTypeOverride>,
}

impl ScanConfig {
    /// The settings of a scan starting now.
    fn settings(&self) -> ScanSettings<'_> {
        ScanSettings {
            data_dir: &self.data_dir,
            cache_dir: &self.cache_dir,
            item_path_case: self.item_path_case,
            person_path_case: self.person_path_case,
            sort: &self.sort,
            walk: WalkOptions {
                parallelism: self.parallelism,
            },
            parallelism: self.parallelism,
            now: Utc::now(),
            metadata_country_code: &self.metadata_country_code,
            probe_hook: self.probe_hook.as_ref(),
            local_providers: &self.local_providers,
            content_types: &self.content_types,
            refresh: &[],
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
}

/// Serialises library scans.
pub struct ScanCoordinator {
    database: Database,
    config: ScanConfigSource,
    /// Requests made so far (a counter).
    requested: watch::Sender<u64>,
    /// The highest request a finished scan served.
    completed: watch::Sender<u64>,
    progress: Mutex<Progress>,
    /// Metadata refreshes the next scan runs.
    refreshes: Mutex<Vec<RefreshScope>>,
    /// Whether a full scan was asked for since the last one started.
    full_scan: AtomicBool,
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
            progress: Mutex::new(Progress::default()),
            refreshes: Mutex::new(Vec::new()),
            full_scan: AtomicBool::new(false),
        }
    }

    /// Asks for a full scan soon; returns the request's number.
    pub fn request_scan(&self) -> u64 {
        self.full_scan.store(true, Ordering::SeqCst);
        self.next_ticket()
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

    /// Scans on requests and every `interval` until `shutdown`.
    pub async fn run(&self, interval: Duration, shutdown: CancellationToken) {
        let mut requests = self.requested.subscribe();
        loop {
            // A request made before this loop subscribed (or during the
            // last scan) is still pending: serve it at once.
            let pending = *requests.borrow() > *self.completed.borrow();
            let mut timer_fired = false;
            if !pending {
                tokio::select! {
                () = shutdown.cancelled() => return,
                () = tokio::time::sleep(interval) => timer_fired = true,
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
            if let Err(error) = self.scan_all(full).await {
                tracing::error!(%error, "library scan failed");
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
        scan::refresh_item_media(&self.database, id, &config.settings()).await
    }

    /// Removes deleted libraries' items, scans every library, then brings
    /// the by-name items (genres, studios, people, artists) up to date.
    async fn scan_all(&self, full: bool) -> Result<(), LibraryError> {
        let config = (self.config)();
        let refreshes = std::mem::take(
            &mut *self
                .refreshes
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        if !full && refreshes.is_empty() {
            return Ok(());
        }
        let mut libraries = self.database.libraries().all().await?;
        if !full && let Some(held) = self.holding_libraries(&libraries, &refreshes).await? {
            libraries.retain(|library| held.contains(&library.id));
        }
        scan::remove_deleted_libraries(&self.database).await?;
        self.lock().queued = libraries.iter().map(|library| library.id).collect();
        for library in &libraries {
            {
                let mut progress = self.lock();
                progress.queued.remove(&library.id);
                progress.active.insert(library.id, 0.0);
            }
            let mut settings = config.settings();
            settings.refresh = &refreshes;
            let report = |share: f64| {
                self.lock().active.insert(library.id, share);
            };
            let result = scan::scan_library(&self.database, library, &settings, &report).await;
            self.lock().active.remove(&library.id);
            match result {
                Ok(done) => tracing::info!(library = %library.name, ?done, "library scanned"),
                Err(error) => {
                    tracing::error!(library = %library.name, %error, "library scan failed")
                }
            }
        }
        self.lock().queued.clear();
        let by_name = ByNameSettings {
            data_dir: &config.data_dir,
            path_case: config.person_path_case,
            sort: &config.sort,
            now: Utc::now(),
        };
        match scan::refresh_by_name_items(&self.database, &by_name).await {
            Ok(done) => tracing::info!(?done, "by-name items refreshed"),
            Err(error) => tracing::error!(%error, "by-name item refresh failed"),
        }
        Ok(())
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

    fn lock(&self) -> std::sync::MutexGuard<'_, Progress> {
        self.progress.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
