//! `AppState`: what every handler can reach.

use std::net::IpAddr;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::OnceLock;

use foxden_core::PathCase;
use foxden_core::ServerIdentity;
use foxden_db::Database;
use foxden_library::build::ChapterSettings;
use foxden_library::build::ContentTypeOverride;
use foxden_library::build::DisabledImageFetchers;
use foxden_library::build::FallbackProbe;
use foxden_library::build::ProbeHook;
use foxden_library::build::SortSettings;
use foxden_library::scan::ChangeHook;
use foxden_library::scan::ProgressHook;
use foxden_library::scan::ScanConfig;
use foxden_library::scan::ScanConfigSource;
use foxden_library::scan::ScanCoordinator;
use foxden_media::adaptive_presets;
use foxden_media::adaptive_presets::EncodeStart;
use foxden_media::backend_chain::BackendChain;
use foxden_media::backend_chain::FallbackPolicy;
use foxden_media::command_line::TranscodeSettings;
use foxden_media::encoder_preset::EncoderPreset;
use foxden_media::encoder_speeds;
use foxden_media::encoder_speeds::EncoderSpeeds;
use foxden_media::encoder_speeds::SpeedLearning;
use foxden_media::encoding_job::EncoderOptions;
use foxden_media::encoding_job::EncodingJob;
use foxden_media::ffmpeg_binary::FfmpegBinary;
use foxden_media::ffprobe_runner::FfprobeRunner;
use foxden_media::gpu_backend::GpuAvailability;
use foxden_media::job_pacing::PacingSource;
use foxden_media::transcode_manager;
use foxden_media::transcode_manager::TranscodeManager;

use crate::ConfigStore;
use crate::config::encoding_settings::EncodingSettings;
use crate::config::transcode_folder;
use crate::library::library_settings_routes;
use foxden_model::generated::objects::ServerConfiguration;
use foxden_providers::MetadataProviders;
use foxden_providers::RemoteImageFetcher;
use uuid::Uuid;

use crate::DenkeeperState;
use crate::ImageService;
use crate::KeyGates;
use crate::MediaState;
use crate::RustpipedState;
use crate::ServerEnvironment;
use crate::ServerWarnings;
use crate::SessionRegistry;
use crate::SignInState;
use crate::SocketFeeds;
use crate::SubtitleExtractions;
use crate::SyncPlayHub;
use crate::events::event_hub::EventHub;
use crate::events::library_change_notifier::LibraryChangeNotifier;
use crate::events::refresh_progress_notifier::RefreshProgressNotifier;
use crate::events::server_events;
use crate::events::webhook_delivery::WebhookDelivery;
use crate::hls::hls_sources::HlsSources;
use crate::images::picture_queue::PictureQueue;
use crate::images::trickplay_refresh::RefreshMode;
use crate::rustpiped::rustpiped_sync_task::RustpipedSyncTask;
use crate::sessions::automatic_progress::AutomaticProgress;
use crate::sessions::session_sockets::SessionSockets;
use crate::sync_play::sync_play_settings_routes;
use crate::tasks::activity_log_cleanup_task::ActivityLogCleanupTask;
use crate::tasks::audio_normalization_task::AudioNormalizationTask;
use crate::tasks::chapter_images_task::ChapterImagesTask;
use crate::tasks::file_cleanup_task::FileCleanupTask;
use crate::tasks::library_scan_task::LibraryScanTask;
use crate::tasks::lyric_scheduled_task::LyricScheduledTask;
use crate::tasks::media_segment_extraction_task::MediaSegmentExtractionTask;
use crate::tasks::splashscreen_task::SplashscreenTask;
use crate::tasks::task_manager::TaskManager;
use crate::tasks::trickplay_images_task::TrickplayImagesTask;
use crate::tasks::trickplay_move_task::TrickplayMoveTask;
use crate::tasks::user_data_cleanup_task::UserDataCleanupTask;

/// The encoder speeds file in the internal data folder.
const ENCODER_SPEEDS_FILE: &str = "encoder-speeds.txt";

/// Shared server state, cheap to clone.
#[derive(Debug, Clone)]
pub struct AppState {
    /// Live server and network configuration.
    pub config: Arc<ConfigStore>,
    /// The migrated database pool.
    pub database: Database,
    /// A second pool to it for background work (scans and scheduled
    /// tasks, on `foxden_os::background`'s runtime):
    /// `Database::another_pool` says why.
    pub background_database: Database,
    /// The server's id, name and version.
    pub identity: Arc<ServerIdentity>,
    /// Paths and startup options.
    pub environment: Arc<ServerEnvironment>,
    /// The active sessions.
    pub sessions: Arc<SessionRegistry>,
    /// The sessions' open WebSockets.
    pub session_sockets: Arc<SessionSockets>,
    /// Server events for plugins (ADR 0061).
    pub events: Arc<EventHub>,
    /// The webhooks events are posted to.
    pub webhooks: Arc<WebhookDelivery>,
    /// The scheduled tasks.
    pub tasks: Arc<TaskManager>,
    /// The playing sessions' automatic progress.
    pub automatic_progress: Arc<AutomaticProgress>,
    /// Library scans (the server runs its loop).
    pub scans: Arc<ScanCoordinator>,
    /// Item image processing.
    pub images: Arc<ImageService>,
    /// NFO image URLs, fetched on first request.
    pub remote_images: Arc<RemoteImageFetcher>,
    /// The metadata providers and external ids.
    pub metadata_providers: Arc<MetadataProviders>,
    /// Problems found at startup, for the dashboard.
    pub warnings: Arc<ServerWarnings>,
    /// Videos waiting for trickplay sets and chapter pictures, and the
    /// turn to make them.
    pub pictures: Arc<PictureQueue>,
    /// LRCLIB, the lyrics provider (P22d, ADR 0067).
    pub lrclib: Arc<foxden_providers::LrcLibClient>,
    /// The SyncPlay groups (ADR 0064).
    pub sync_play: Arc<SyncPlayHub>,
    /// Transcoding, streaming and their caches.
    pub media: MediaState,
    /// What subscribed WebSockets are sent.
    pub feeds: SocketFeeds,
    /// QuickConnect, OpenID Connect and the login throttle.
    pub sign_in: SignInState,
    /// rustpiped links (P20.9).
    pub rustpiped: RustpipedState,
    /// The Denkeeper connection (ADR 0081).
    pub denkeeper: DenkeeperState,
    /// One change at a time to a user's data (played state, position,
    /// favourites): each reads the row, changes it and writes it whole,
    /// so a progress report and a favourite toggle would otherwise lose
    /// one of the two.
    pub user_data_changes: Arc<KeyGates<Uuid>>,
    /// A `TranscodingTempPath` that `transcode_folder::problems` refused
    /// at startup (over the media or the server's own folders, set by hand
    /// in the file): jobs and the cache cleanup use `<cache>/transcodes`
    /// instead (audit 2026-12-25).
    refused_transcode_folder: Arc<OnceLock<PathBuf>>,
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
        let remote_images = remote_image_fetcher(&environment, &identity);
        let subtitle_extractions = Arc::new(SubtitleExtractions::new(
            environment.paths.internal_data_dir(),
        ));
        let metadata_providers = Arc::new(MetadataProviders::new());
        let hls_sources = Arc::new(HlsSources::default());
        let library_change_notifier =
            Arc::new(LibraryChangeNotifier::new(Arc::clone(&hls_sources)));
        let refresh_progress_notifier = Arc::new(RefreshProgressNotifier::new());
        let pictures = Arc::new(PictureQueue::new());
        let sync_play = Arc::new(SyncPlayHub::new(
            sync_play_settings_routes::load(&config).to_settings(),
        ));
        let events = Arc::new(EventHub::new());
        let agent = user_agent(&identity);
        let webhooks = Arc::new(WebhookDelivery::new(&agent, events.instance()));
        let rustpiped_http =
            foxden_providers::RustpipedClient::http_client(&agent).expect("the HTTP client builds");
        // Its own: it follows no redirects, which would take the key along.
        let denkeeper_http =
            foxden_providers::DenkeeperClient::http_client(&agent).expect("the HTTP client builds");
        // LRCLIB asks clients to name themselves.
        let lrclib = foxden_providers::LrcLibClient::new(
            foxden_providers::LRCLIB_URL,
            &format!("{agent} foxden-lrclib"),
        )
        .expect("the LRCLIB client builds");
        let ffprobe = Arc::new(OnceLock::new());
        let hooks = ScanHooks {
            ffprobe: Arc::clone(&ffprobe),
            pictures: Arc::clone(&pictures),
            subtitle_extractions: Arc::clone(&subtitle_extractions),
            providers: Arc::clone(&metadata_providers),
            library_changes: Arc::clone(&library_change_notifier),
            refresh_progress: Arc::clone(&refresh_progress_notifier),
            events: Arc::clone(&events),
        };
        let source = scan_config_source(Arc::clone(&config), Arc::clone(&environment), hooks);
        let background_database = database.another_pool();
        let scans = Arc::new(ScanCoordinator::new(background_database.clone(), source));
        let transcodes = Arc::new(TranscodeManager::new(pacing_source(&config)));
        let tasks = scheduled_tasks(&environment);
        Self {
            config,
            database,
            background_database,
            identity,
            environment,
            sessions: Arc::new(SessionRegistry::new()),
            session_sockets: Arc::new(SessionSockets::new()),
            events,
            webhooks,
            automatic_progress: Arc::new(AutomaticProgress::new()),
            tasks,
            scans,
            images,
            remote_images,
            metadata_providers,
            warnings: Arc::new(ServerWarnings::new()),
            pictures,
            lrclib,
            sync_play,
            media: MediaState::new(transcodes, subtitle_extractions, hls_sources, ffprobe),
            feeds: SocketFeeds::new(library_change_notifier, refresh_progress_notifier),
            sign_in: SignInState::new(),
            denkeeper: DenkeeperState::new(denkeeper_http),
            rustpiped: RustpipedState::new(rustpiped_http),
            user_data_changes: Arc::new(KeyGates::default()),
            refused_transcode_folder: Arc::new(OnceLock::new()),
        }
    }

    /// `GetTranscodePath`: `TranscodingTempPath`, else
    /// `<cache>/transcodes`; also that when the folder set is the one
    /// refused at startup (`empty_transcode_folder`).
    #[must_use]
    pub fn transcode_folder(&self) -> PathBuf {
        let configured = self
            .config
            .encoding()
            .ok()
            .and_then(|options| options.transcoding_temp_path)
            .filter(|path| !path.is_empty())
            .map(PathBuf::from);
        match configured {
            Some(folder) if self.refused_transcode_folder.get() != Some(&folder) => folder,
            _ => self.environment.paths.transcode_dir(),
        }
    }

    /// `DeleteEncodedMediaCache` at startup: no ffmpeg job survives a
    /// restart, so neither do their files. A folder that
    /// `transcode_folder::problems` refuses (over the media or the
    /// server's own folders, e.g. set by hand in the file) is left
    /// alone, and `transcode_folder` names `<cache>/transcodes` from
    /// then on.
    pub async fn empty_transcode_folder(&self) {
        let mut folder = self.transcode_folder();
        let libraries = match self.database.libraries().all().await {
            Ok(libraries) => libraries,
            Err(error) => {
                tracing::error!(%error, "cannot read the libraries; the transcode folder is not emptied");
                return;
            }
        };
        let mut locations = Vec::new();
        for library in &libraries {
            locations.extend(library.locations());
        }
        let problems = transcode_folder::problems(&folder, &locations, &self.environment.paths);
        if !problems.is_empty() {
            tracing::error!(
                folder = %folder.display(),
                problems = %problems.join(" "),
                "the transcode folder is refused; transcodes go to the cache folder until TranscodingTempPath names a folder of its own"
            );
            let _ = self.refused_transcode_folder.set(folder);
            folder = self.transcode_folder();
        }
        let emptied = tokio::task::spawn_blocking(move || {
            transcode_manager::empty_transcode_folder(&folder);
        })
        .await;
        if let Err(error) = emptied {
            tracing::error!(%error, "emptying the transcode folder failed");
        }
    }

    /// The preset of a software encode of `job` that Jellyfin would run
    /// at `default` (ADR 0025), `forced` by a change during playback, set
    /// in `settings`, for `workers` segment-parallel workers (1: one
    /// ffmpeg); where its speed is learned.
    pub(crate) fn plan_preset(
        &self,
        job: &EncodingJob,
        default: EncoderPreset,
        forced: Option<EncoderPreset>,
        workers: usize,
        settings: &mut TranscodeSettings,
    ) -> Option<SpeedLearning> {
        let start = EncodeStart {
            job,
            default,
            configured: settings.video.encoder_preset,
            others: self.media.transcodes.running_encodes(),
            workers,
            forced,
        };
        let rule = self.config.transcoding().adaptive_presets();
        let plan = adaptive_presets::plan(rule, &self.media.encoder_speeds, start);
        if let Some(preset) = plan.preset {
            settings.video.encoder_preset = Some(preset);
        }
        plan.learning
    }

    /// The encoders' options for streaming jobs: the codecs the
    /// administrator lets the server encode (`AllowHevcEncoding`,
    /// `AllowAv1Encoding`), what the ffmpeg found can remove from video
    /// copies and whether it tone maps.
    #[must_use]
    pub fn encoder_options(&self) -> EncoderOptions {
        let settings = EncodingSettings::read(&self.config);
        let found = self.media.ffmpeg.as_ref();
        EncoderOptions {
            allow_hevc_encoding: settings.allow_hevc_encoding.unwrap_or(false),
            allow_av1_encoding: settings.allow_av1_encoding.unwrap_or(false),
            bitstream_options: found
                .map(|found| found.bitstream_options)
                .unwrap_or_default(),
            tonemapx: found.is_some_and(|found| found.tonemapx_supported),
        }
    }

    /// The media backends in order, under the current fallback policy.
    #[must_use]
    pub fn backends(&self) -> BackendChain {
        BackendChain::new(
            self.config.transcoding().fallback_policy(),
            self.media.gpu.clone(),
            self.media.ffmpeg.as_ref().map(|found| found.ffmpeg.clone()),
        )
    }

    /// `MediaEncoder.SetFFmpegPath` at startup (blocking: runs
    /// `ffmpeg -version`): the binary from `startup_option`, the `encoding`
    /// configuration or `$PATH`; without one, and with the `Ffmpeg`
    /// fallback policy, a warning for the logs and the dashboard. The
    /// ffprobe beside it, once `ffprobe -version` runs, becomes the scans'
    /// fallback probe (ADR 0009); one that does not run is logged once.
    pub fn find_ffmpeg(&mut self, startup_option: Option<&str>) {
        let configured = self
            .config
            .encoding()
            .ok()
            .and_then(|options| options.encoder_app_path);
        match FfmpegBinary::find(startup_option, configured.as_deref()) {
            Ok(found) => {
                tracing::info!(ffmpeg = %found.ffmpeg.display(), version = ?found.version, "FFmpeg found");
                let path = self
                    .environment
                    .paths
                    .internal_data_dir()
                    .join(ENCODER_SPEEDS_FILE);
                let host = encoder_speeds::host_fingerprint(&found.version);
                self.media.encoder_speeds = Arc::new(EncoderSpeeds::open(&path, &host));
                match FfprobeRunner::try_new(&found.ffprobe) {
                    Ok(runner) => {
                        let _ = self.media.ffprobe.set(runner);
                    }
                    Err(error) => tracing::warn!(
                        ffprobe = %found.ffprobe.display(),
                        %error,
                        "ffprobe does not run: media files the native probe does not read get no \
                         media facts"
                    ),
                }
                self.media.ffmpeg = Some(found);
            }
            Err(missing) => {
                tracing::error!("{missing}");
                if self.config.transcoding().fallback_policy() == FallbackPolicy::Ffmpeg {
                    self.warnings.add(format!(
                        "No usable jellyfin-ffmpeg was found ({missing}); media that needs transcoding \
                         will not play until one is installed (--ffmpeg, JELLYFIN_FFMPEG or $PATH)."
                    ));
                }
            }
        }
    }

    /// This state for work on the background runtime
    /// (`foxden_os::background`): its database is the background pool.
    #[must_use]
    pub fn for_background(&self) -> Self {
        let mut state = self.clone();
        state.database = self.background_database.clone();
        state
    }

    /// Looks for a Vulkan Video device at startup (blocking, about a
    /// tenth of a second) for the GPU backend.
    pub fn probe_gpu(&mut self) {
        self.media.gpu = match foxden_gpu::probe() {
            Ok(capabilities) => {
                tracing::info!(gpu = %capabilities, "Vulkan Video device found");
                if capabilities.encode_queue_family.is_none() {
                    let why = capabilities
                        .hidden_encoding
                        .unwrap_or("it has no encode queue");
                    tracing::warn!(
                        "{} decodes video but does not encode it, so GPU transcoding is off: {why}",
                        capabilities.device_name
                    );
                }
                GpuAvailability::Found(capabilities)
            }
            Err(missing) => {
                tracing::info!("No GPU pipeline: {missing}");
                GpuAvailability::Missing(missing.to_string())
            }
        };
    }

    /// Jellyfin `NetworkManager.IsInLocalNetwork` with the current network
    /// configuration.
    #[must_use]
    pub fn is_in_local_network(&self, address: IpAddr) -> bool {
        self.config.local_network().contains(address)
    }
}

/// The NFO image fetcher, identifying itself as the server.
fn remote_image_fetcher(
    environment: &ServerEnvironment,
    identity: &ServerIdentity,
) -> Arc<RemoteImageFetcher> {
    Arc::new(
        RemoteImageFetcher::new(&environment.paths.cache_dir, &user_agent(identity))
            .expect("the HTTP client builds with the ring provider"),
    )
}

/// The `User-Agent` of the server's own requests.
fn user_agent(identity: &ServerIdentity) -> String {
    format!("Jellyfin-Server/{}", identity.version)
}

/// What scans run besides the scan itself.
struct ScanHooks {
    /// The ffprobe found at startup (ADR 0009).
    ffprobe: Arc<OnceLock<FfprobeRunner>>,
    pictures: Arc<PictureQueue>,
    subtitle_extractions: Arc<SubtitleExtractions>,
    providers: Arc<MetadataProviders>,
    library_changes: Arc<LibraryChangeNotifier>,
    refresh_progress: Arc<RefreshProgressNotifier>,
    events: Arc<EventHub>,
}

/// The server's scheduled tasks.
fn scheduled_tasks(environment: &ServerEnvironment) -> Arc<TaskManager> {
    Arc::new(TaskManager::new(
        &environment.paths,
        vec![
            Box::new(LibraryScanTask),
            Box::new(FileCleanupTask::Transcode),
            Box::new(FileCleanupTask::Cache),
            Box::new(FileCleanupTask::Logs),
            Box::new(ActivityLogCleanupTask),
            Box::new(UserDataCleanupTask),
            Box::new(AudioNormalizationTask),
            Box::new(SplashscreenTask),
            Box::new(MediaSegmentExtractionTask),
            Box::new(TrickplayImagesTask),
            Box::new(ChapterImagesTask),
            Box::new(TrickplayMoveTask),
            Box::new(LyricScheduledTask),
            Box::new(RustpipedSyncTask::full()),
            Box::new(RustpipedSyncTask::live()),
        ],
    ))
}

/// Scan settings read from the live server configuration.
fn scan_config_source(
    config: Arc<ConfigStore>,
    environment: Arc<ServerEnvironment>,
    hooks: ScanHooks,
) -> ScanConfigSource {
    let probe_hook = subtitle_extraction_hook(hooks.subtitle_extractions);
    let change_hook = {
        let config = Arc::clone(&config);
        let notifier = hooks.library_changes;
        let pictures = hooks.pictures;
        let events = hooks.events;
        ChangeHook::new(move |changes| {
            notifier.record(&config, changes);
            server_events::library_changed(&events, changes);
            for item in changes.added.iter().chain(&changes.updated) {
                if !item.is_folder && item.has_path {
                    pictures.queue(item.id, RefreshMode::Missing);
                }
            }
        })
    };
    let progress_hook = {
        let notifier = hooks.refresh_progress;
        ProgressHook::new(move |step| notifier.tell(step))
    };
    let providers = hooks.providers;
    let ffprobe = hooks.ffprobe;
    Arc::new(move || {
        let server = config.server();
        let fanout = usize::try_from(server.library_scan_fanout_concurrency).unwrap_or(0);
        let parallelism = if fanout > 0 {
            fanout
        } else {
            std::thread::available_parallelism().map_or(4, std::num::NonZeroUsize::get)
        };
        ScanConfig {
            data_dir: environment.paths.data_dir.clone(),
            cache_dir: environment.paths.cache_dir.clone(),
            trickplay: environment.paths.trickplay.clone(),
            item_path_case: PathCase::from_sensitive(server.enable_case_sensitive_item_ids),
            // Normalized by-name ids ignore case.
            person_path_case: PathCase::from_sensitive(!server.enable_normalized_item_by_name_ids),
            sort: SortSettings {
                remove_words: server.sort_remove_words.clone(),
                remove_characters: server.sort_remove_characters.clone(),
                replace_characters: server.sort_replace_characters.clone(),
            },
            parallelism,
            metadata_country_code: server.metadata_country_code.clone(),
            metadata_language: server.preferred_metadata_language.clone(),
            chapters: ChapterSettings {
                dummy_duration_seconds: server.dummy_chapter_duration,
                ui_culture: server.ui_culture.clone(),
            },
            probe_hook: Some(probe_hook.clone()),
            fallback_probe: ffprobe.get().map(ffprobe_fallback),
            change_hook: Some(change_hook.clone()),
            progress_hook: Some(progress_hook.clone()),
            local_providers: providers.local().to_vec(),
            content_types: content_type_overrides(&server),
            disabled_image_fetchers: disabled_image_fetchers(&server),
            disc_folders: library_settings_routes::load(&config).disc_folders,
        }
    })
}

/// `ContentTypes` as the scan reads them (pairs Jellyfin would ignore are
/// left out).
fn content_type_overrides(server: &ServerConfiguration) -> Vec<ContentTypeOverride> {
    let mut overrides = Vec::new();
    for pair in &server.content_types {
        let name = pair.name.as_deref().unwrap_or_default();
        let value = pair.value.as_deref().unwrap_or_default();
        if let Some(found) = ContentTypeOverride::from_pair(name, value) {
            overrides.push(found);
        }
    }
    overrides
}

/// `MetadataOptions[].DisabledImageFetchers` as the scan reads them
/// (options without an item type match no item, as in Jellyfin).
pub(crate) fn disabled_image_fetchers(server: &ServerConfiguration) -> Vec<DisabledImageFetchers> {
    let mut disabled = Vec::new();
    for options in &server.metadata_options {
        if let Some(item_type) = &options.item_type {
            disabled.push(DisabledImageFetchers {
                item_type: item_type.clone(),
                fetchers: options.disabled_image_fetchers.clone().unwrap_or_default(),
            });
        }
    }
    disabled
}

/// Queues each probed file's embedded text subtitles for extraction into
/// the subtitle cache after the scan, ADR 0021.
fn subtitle_extraction_hook(extractions: Arc<SubtitleExtractions>) -> ProbeHook {
    ProbeHook::new(move |probed| {
        extractions.queue_probed(probed.item.as_uuid(), probed.path, probed.result);
    })
}

/// Probes the media files foxden-probe does not read with `ffprobe`
/// (ADR 0009).
fn ffprobe_fallback(ffprobe: &FfprobeRunner) -> FallbackProbe {
    let ffprobe = ffprobe.clone();
    FallbackProbe::new(move |path: &Path| ffprobe.probe(path))
}

/// The throttling and segment deletion settings, read from the `encoding`
/// configuration on every tick (Jellyfin's defaults for missing keys).
fn pacing_source(config: &Arc<ConfigStore>) -> PacingSource {
    let config = Arc::clone(config);
    Arc::new(move || EncodingSettings::read(&config).pacing())
}
