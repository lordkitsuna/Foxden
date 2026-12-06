//! `AppState`: what every handler can reach.

use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::Arc;

use jf_auth::LoginThrottle;
use jf_core::LocalNetwork;
use jf_core::PathCase;
use jf_core::ServerIdentity;
use jf_db::Database;
use jf_library::build::ProbeHook;
use jf_library::build::SortSettings;
use jf_library::scan::ScanConfig;
use jf_library::scan::ScanConfigSource;
use jf_library::scan::ScanCoordinator;
use jf_media::subtitles::SubtitleCache;

use crate::ConfigStore;
use crate::HlsJobs;
use jf_providers::RemoteImageFetcher;

use crate::ImageService;
use crate::QuickConnect;
use crate::ServerEnvironment;
use crate::SessionRegistry;

/// Shared server state, cheap to clone.
#[derive(Debug, Clone)]
pub struct AppState {
    /// Live server and network configuration.
    pub config: Arc<ConfigStore>,
    /// The migrated database pool.
    pub database: Database,
    /// The server's id, name and version.
    pub identity: Arc<ServerIdentity>,
    /// Paths and startup options.
    pub environment: Arc<ServerEnvironment>,
    /// The active sessions.
    pub sessions: Arc<SessionRegistry>,
    /// Pending and authorized QuickConnect requests.
    pub quick_connect: Arc<QuickConnect>,
    /// Failed logins per client address.
    pub login_throttle: Arc<LoginThrottle>,
    /// Library scans (the server runs its loop).
    pub scans: Arc<ScanCoordinator>,
    /// Item image processing.
    pub images: Arc<ImageService>,
    /// NFO image URLs, fetched on first request.
    pub remote_images: Arc<RemoteImageFetcher>,
    /// The open remux sources of HLS playbacks.
    pub hls_jobs: Arc<HlsJobs>,
}

impl AppState {
    /// State with no active sessions or QuickConnect requests.
    ///
    /// # Panics
    /// The HTTP client for remote images cannot be built (TLS set-up is
    /// broken).
    #[must_use]
    pub fn new(
        config: Arc<ConfigStore>,
        database: Database,
        identity: Arc<ServerIdentity>,
        environment: Arc<ServerEnvironment>,
    ) -> Self {
        let images = Arc::new(ImageService::new(
            &environment.paths.cache_dir.join("images"),
            config.server().parallel_image_encoding_limit,
        ));
        let user_agent = format!("Jellyfin-Server/{}", identity.version);
        let remote_images = Arc::new(
            RemoteImageFetcher::new(&environment.paths.cache_dir, &user_agent)
                .expect("the HTTP client builds with the ring provider"),
        );
        let scans = Arc::new(ScanCoordinator::new(
            database.clone(),
            scan_config_source(Arc::clone(&config), Arc::clone(&environment)),
        ));
        Self {
            config,
            database,
            identity,
            environment,
            sessions: Arc::new(SessionRegistry::new()),
            quick_connect: Arc::new(QuickConnect::new()),
            login_throttle: Arc::new(LoginThrottle::new()),
            scans,
            images,
            remote_images,
            hls_jobs: Arc::new(HlsJobs::new()),
        }
    }

    /// Jellyfin `NetworkManager.IsInLocalNetwork` with the current network
    /// configuration.
    #[must_use]
    pub fn is_in_local_network(&self, address: IpAddr) -> bool {
        let network = self.config.network();
        LocalNetwork::from_settings(
            &network.local_network_subnets,
            network.enable_i_pv4,
            network.enable_i_pv6,
        )
        .contains(address)
    }
}

/// Scan settings read from the live server configuration.
fn scan_config_source(
    config: Arc<ConfigStore>,
    environment: Arc<ServerEnvironment>,
) -> ScanConfigSource {
    let probe_hook = subtitle_extraction_hook(environment.paths.internal_data_dir());
    Arc::new(move || {
        let server = config.server();
        let case = |sensitive: bool| {
            if sensitive {
                PathCase::Sensitive
            } else {
                PathCase::Insensitive
            }
        };
        let fanout = usize::try_from(server.library_scan_fanout_concurrency).unwrap_or(0);
        let parallelism = if fanout > 0 {
            fanout
        } else {
            std::thread::available_parallelism().map_or(4, std::num::NonZeroUsize::get)
        };
        ScanConfig {
            data_dir: environment.paths.data_dir.clone(),
            cache_dir: environment.paths.cache_dir.clone(),
            item_path_case: case(server.enable_case_sensitive_item_ids),
            // Normalized by-name ids ignore case.
            person_path_case: case(!server.enable_normalized_item_by_name_ids),
            sort: SortSettings {
                remove_words: server.sort_remove_words.clone(),
                remove_characters: server.sort_remove_characters.clone(),
                replace_characters: server.sort_replace_characters.clone(),
            },
            parallelism,
            metadata_country_code: server.metadata_country_code.clone(),
            probe_hook: Some(probe_hook.clone()),
        }
    })
}

/// Extracts each probed file's embedded text subtitles into the subtitle
/// cache below `data_path` (Jellyfin's `DataPath`), ADR 0021.
fn subtitle_extraction_hook(data_path: PathBuf) -> ProbeHook {
    ProbeHook::new(move |probed| {
        let cache = SubtitleCache::new(&data_path, probed.item.as_uuid());
        if let Err(error) = cache.store_extracted(probed.path, probed.result) {
            tracing::warn!(file = %probed.path.display(), %error, "cannot extract subtitles");
        }
    })
}
