//! `ScanSettings`: what one library scan works with.

use std::path::PathBuf;
use std::sync::Arc;

use chrono::DateTime;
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
use crate::build::RefreshScope;
use crate::build::SortSettings;

/// Server settings a scan uses.
#[derive(Debug, Clone, Copy)]
pub struct ScanSettings<'a> {
    /// Jellyfin's program data path.
    pub data_dir: &'a std::path::Path,
    /// The cache folder (extracted cover art).
    pub cache_dir: &'a std::path::Path,
    /// The server's trickplay folder (ADR 0071).
    pub trickplay: &'a TrickplayStore,
    /// `EnableCaseSensitiveItemIds`.
    pub item_path_case: PathCase,
    /// `EnableNormalizedItemByNameIds` (people).
    pub person_path_case: PathCase,
    pub sort: &'a SortSettings,
    /// The file operations it may run at once, shared with the libraries
    /// scanned at the same time.
    pub permits: &'a IoPermits,
    pub now: DateTime<Utc>,
    /// The server's `MetadataCountryCode`, whose rating system scores
    /// parental ratings.
    pub metadata_country_code: &'a str,
    /// The server's `PreferredMetadataLanguage`, for libraries that set
    /// none (series grouping keys).
    pub metadata_language: &'a str,
    /// Dummy chapters and chapter names.
    pub chapters: &'a ChapterSettings,
    /// Run on each probed media file.
    pub probe_hook: Option<&'a ProbeHook>,
    /// Probes the media files foxden-probe does not read (ADR 0009).
    pub fallback_probe: Option<&'a FallbackProbe>,
    /// Folders whose content type was set (`ContentTypes`).
    pub content_types: &'a [ContentTypeOverride],
    /// The server's turned-off image fetchers per item type, for items
    /// whose library has no type options for their type.
    pub disabled_image_fetchers: &'a [DisabledImageFetchers],
    /// The local metadata providers (`MetadataProviders::local`), ordered
    /// per library by its `LocalMetadataReaderOrder`.
    pub local_providers: &'a [Arc<dyn LocalMetadataProvider>],
    /// Metadata refreshes of items and the items below them; those not
    /// in this library match nothing (empty for a plain scan).
    pub refresh: &'a [RefreshScope],
    /// Disc folders number the discs of badly tagged albums (P23.8q).
    pub disc_folders: bool,
    /// Only these top-level folders of the media folders are scanned
    /// (the series, movie or artist folders the library monitor saw
    /// change): nothing else is walked, loaded or removed. Libraries of
    /// other types, and none here, are scanned whole.
    pub folders: Option<&'a [PathBuf]>,
}
