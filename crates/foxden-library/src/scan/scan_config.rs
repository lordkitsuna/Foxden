//! `ScanConfig`: the server settings a scan reads, fetched afresh for
//! every scan.

use std::path::PathBuf;
use std::sync::Arc;

use chrono::Utc;
use foxden_core::PathCase;
use foxden_core::TrickplayStore;

use crate::IoPermits;
use crate::build::ChapterSettings;
use crate::build::ContentTypeOverride;
use crate::build::DisabledImageFetchers;
use crate::build::FallbackProbe;
use crate::build::LocalMetadataProvider;
use crate::build::ProbeHook;
use crate::build::SortSettings;
use crate::scan::ChangeHook;
use crate::scan::ProgressHook;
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
    /// Probes the media files foxden-probe does not read (the server's
    /// ffprobe, ADR 0009; none without one).
    pub fallback_probe: Option<FallbackProbe>,
    /// Told what each library scan changed (the server's notifications).
    pub change_hook: Option<ChangeHook>,
    /// Told how each library scan is getting on.
    pub progress_hook: Option<ProgressHook>,
    /// The local metadata providers (the NFO readers by default).
    pub local_providers: Vec<Arc<dyn LocalMetadataProvider>>,
    /// Folders whose content type was set (`ContentTypes`).
    pub content_types: Vec<ContentTypeOverride>,
    /// The server's `MetadataOptions[].DisabledImageFetchers`.
    pub disabled_image_fetchers: Vec<DisabledImageFetchers>,
    /// Disc folders number the discs of badly tagged albums (P23.8q).
    pub disc_folders: bool,
}

impl ScanConfig {
    /// The settings of a scan starting now, within `permits`.
    pub(crate) fn settings<'a>(&'a self, permits: &'a IoPermits) -> ScanSettings<'a> {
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
            fallback_probe: self.fallback_probe.as_ref(),
            local_providers: &self.local_providers,
            content_types: &self.content_types,
            disabled_image_fetchers: &self.disabled_image_fetchers,
            refresh: &[],
            disc_folders: self.disc_folders,
            folders: None,
        }
    }
}

/// Where the coordinator gets its settings.
pub type ScanConfigSource = Arc<dyn Fn() -> ScanConfig + Send + Sync>;
