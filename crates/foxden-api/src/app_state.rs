//! `AppState`: what every handler can reach.

use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::Arc;

use foxden_auth::LoginThrottle;
use foxden_auth::OidcClient;
use foxden_core::LocalNetwork;
use foxden_core::PathCase;
use foxden_core::ServerIdentity;
use foxden_db::Database;
use foxden_library::build::ChapterSettings;
use foxden_library::build::ContentTypeOverride;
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
use foxden_media::gpu_backend::GpuAvailability;
use foxden_media::job_pacing::PacingSource;
use foxden_media::shared_gpu::SharedGpu;
use foxden_media::transcode_manager;
use foxden_media::transcode_manager::TranscodeManager;

use crate::ConfigStore;
use crate::HlsJobs;
use crate::encoding_settings::EncodingSettings;
use crate::library_settings_routes;
use crate::remote_detail::RemoteDetails;
use crate::remote_playback::RemotePlaylists;
use crate::rustpiped_history::HistoryPushes;
use crate::rustpiped_sync::LiveSeen;
use foxden_model::generated::objects::ServerConfiguration;
use foxden_providers::MetadataProviders;
use foxden_providers::RemoteImageFetcher;

use crate::ImageService;
use crate::KeyGates;
use crate::QuickConnect;
use crate::ServerEnvironment;
use crate::ServerWarnings;
use crate::SessionRegistry;
use crate::SubtitleExtractions;
use crate::SyncPlayHub;
use crate::activity_log_cleanup_task::ActivityLogCleanupTask;
use crate::activity_log_listener::ActivityLogListener;
use crate::audio_normalization_task::AudioNormalizationTask;
use crate::automatic_progress::AutomaticProgress;
use crate::chapter_images_task::ChapterImagesTask;
use crate::event_hub::EventHub;
use crate::file_cleanup_task::FileCleanupTask;
use crate::library_change_notifier::LibraryChangeNotifier;
use crate::library_scan_task::LibraryScanTask;
use crate::lyric_scheduled_task::LyricScheduledTask;
use crate::media_segment_extraction_task::MediaSegmentExtractionTask;
use crate::picture_queue::PictureQueue;
use crate::refresh_progress_notifier::RefreshProgressNotifier;
use crate::rustpiped_sync_task::RustpipedSyncTask;
use crate::scheduled_tasks_listener::ScheduledTasksListener;
use crate::server_events;
use crate::session_sockets::SessionSockets;
use crate::sessions_listener::SessionsListener;
use crate::splashscreen_task::SplashscreenTask;
use crate::sync_play_settings_routes;
use crate::task_manager::TaskManager;
use crate::transcode_summaries::TranscodeSummaries;
use crate::trickplay_images_task::TrickplayImagesTask;
use crate::trickplay_move_task::TrickplayMoveTask;
use crate::trickplay_refresh::RefreshMode;
use crate::user_data_cleanup_task::UserDataCleanupTask;
use crate::user_data_notifier::UserDataNotifier;
use crate::webhook_delivery::WebhookDelivery;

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
    /// The sockets following the session list (`SessionsStart`).
    pub sessions_listener: Arc<SessionsListener>,
    /// Server events for plugins (ADR 0061).
    pub events: Arc<EventHub>,
    /// The webhooks events are posted to.
    pub webhooks: Arc<WebhookDelivery>,
    /// The scheduled tasks.
    pub tasks: Arc<TaskManager>,
    /// The sockets subscribed to the activity log.
    pub activity_log_listener: Arc<ActivityLogListener>,
    /// The sockets subscribed to task lists.
    pub scheduled_tasks_listener: Arc<ScheduledTasksListener>,
    /// The playing sessions' automatic progress.
    pub automatic_progress: Arc<AutomaticProgress>,
    /// `UserDataChanged` messages waiting to be sent.
    pub user_data_notifier: Arc<UserDataNotifier>,
    /// `LibraryChanged` messages waiting to be sent.
    pub library_change_notifier: Arc<LibraryChangeNotifier>,
    /// `RefreshProgress` messages waiting to be sent.
    pub refresh_progress_notifier: Arc<RefreshProgressNotifier>,
    /// Pending and authorized QuickConnect requests.
    pub quick_connect: Arc<QuickConnect>,
    /// Failed logins per client address.
    pub login_throttle: Arc<LoginThrottle>,
    /// OpenID Connect sign-ins under way, provider documents.
    pub oidc: Arc<OidcClient>,
    /// Library scans (the server runs its loop).
    pub scans: Arc<ScanCoordinator>,
    /// Item image processing.
    pub images: Arc<ImageService>,
    /// NFO image URLs, fetched on first request.
    pub remote_images: Arc<RemoteImageFetcher>,
    /// The metadata providers and external ids.
    pub metadata_providers: Arc<MetadataProviders>,
    /// The open remux sources of HLS playbacks.
    pub hls_jobs: Arc<HlsJobs>,
    /// The subtitle cache and its extractions (ADR 0021).
    pub subtitle_extractions: Arc<SubtitleExtractions>,
    /// One font extraction per attachment folder at a time.
    pub attachment_extractions: Arc<KeyGates<PathBuf>>,
    /// The running ffmpeg jobs.
    pub transcodes: Arc<TranscodeManager>,
    /// What each device's transcode makes, for its session.
    pub transcode_summaries: Arc<TranscodeSummaries>,
    /// How fast this host encodes (ADR 0025): in memory until ffmpeg is
    /// found, then kept in the data folder.
    pub encoder_speeds: Arc<EncoderSpeeds>,
    /// The jellyfin-ffmpeg binary found at startup, if any.
    pub ffmpeg: Option<FfmpegBinary>,
    /// The Vulkan Video device found at startup (`probe_gpu`), if any.
    pub gpu: GpuAvailability,
    /// The device GPU transcodes share, opened by the first.
    pub gpu_device: Arc<SharedGpu>,
    /// Problems found at startup, for the dashboard.
    pub warnings: Arc<ServerWarnings>,
    /// Videos waiting for trickplay sets and chapter pictures, and the
    /// turn to make them.
    pub pictures: Arc<PictureQueue>,
    /// The HTTP client every user's rustpiped link shares (P20.9).
    pub rustpiped_http: reqwest::Client,
    /// LRCLIB, the lyrics provider (P22d, ADR 0067).
    pub lrclib: Arc<foxden_providers::LrcLibClient>,
    /// Held by the rustpiped sync: one at a time (the task and a fresh
    /// link may overlap).
    pub rustpiped_sync_turn: Arc<tokio::sync::Mutex<()>>,
    /// rustpiped master playlists read lately (P20.9d).
    pub remote_playlists: Arc<RemotePlaylists>,
    /// rustpiped video details read lately (P20.9e).
    pub remote_details: Arc<RemoteDetails>,
    /// Each user's live broadcasts at their last rustpiped sync (P20.9f).
    pub rustpiped_live_seen: Arc<LiveSeen>,
    /// When each user's rustpiped videos were last pushed (P20.9g).
    pub rustpiped_history_pushes: Arc<HistoryPushes>,
    /// The SyncPlay groups (ADR 0064).
    pub sync_play: Arc<SyncPlayHub>,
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
        let library_change_notifier = Arc::new(LibraryChangeNotifier::new());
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
        // LRCLIB asks clients to name themselves.
        let lrclib = foxden_providers::LrcLibClient::new(
            foxden_providers::LRCLIB_URL,
            &format!("{agent} foxden-lrclib"),
        )
        .expect("the LRCLIB client builds");
        let hooks = ScanHooks {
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
            sessions_listener: Arc::new(SessionsListener::new()),
            events,
            webhooks,
            automatic_progress: Arc::new(AutomaticProgress::new()),
            tasks,
            scheduled_tasks_listener: Arc::new(ScheduledTasksListener::new()),
            activity_log_listener: Arc::new(ActivityLogListener::new()),
            user_data_notifier: Arc::new(UserDataNotifier::new()),
            library_change_notifier,
            refresh_progress_notifier,
            quick_connect: Arc::new(QuickConnect::new()),
            login_throttle: Arc::new(LoginThrottle::new()),
            oidc: Arc::new(OidcClient::new().expect("the HTTP client builds")),
            scans,
            images,
            remote_images,
            metadata_providers,
            hls_jobs: Arc::new(HlsJobs::new()),
            subtitle_extractions,
            attachment_extractions: Arc::new(KeyGates::default()),
            transcodes,
            transcode_summaries: Arc::new(TranscodeSummaries::new()),
            encoder_speeds: Arc::new(EncoderSpeeds::default()),
            ffmpeg: None,
            gpu: GpuAvailability::Missing("not probed".to_owned()),
            gpu_device: Arc::new(SharedGpu::new()),
            warnings: Arc::new(ServerWarnings::new()),
            pictures,
            rustpiped_http,
            lrclib,
            rustpiped_sync_turn: Arc::new(tokio::sync::Mutex::new(())),
            remote_playlists: Arc::new(RemotePlaylists::default()),
            remote_details: Arc::new(RemoteDetails::default()),
            rustpiped_live_seen: Arc::new(LiveSeen::default()),
            rustpiped_history_pushes: Arc::new(HistoryPushes::default()),
            sync_play,
        }
    }

    /// `GetTranscodePath`: `TranscodingTempPath`, else
    /// `<cache>/transcodes`.
    #[must_use]
    pub fn transcode_folder(&self) -> PathBuf {
        self.config
            .encoding()
            .ok()
            .and_then(|options| options.transcoding_temp_path)
            .filter(|path| !path.is_empty())
            .map_or_else(|| self.environment.paths.transcode_dir(), PathBuf::from)
    }

    /// `DeleteEncodedMediaCache` at startup (blocking): no ffmpeg job
    /// survives a restart, so neither do their files.
    pub fn empty_transcode_folder(&self) {
        transcode_manager::empty_transcode_folder(&self.transcode_folder());
    }

    /// The preset of a software encode of `job` that Jellyfin would run
    /// at `default` (ADR 0025), `forced` by a change during playback, set
    /// in `settings`; where its speed is learned.
    pub(crate) fn plan_preset(
        &self,
        job: &EncodingJob,
        default: EncoderPreset,
        forced: Option<EncoderPreset>,
        settings: &mut TranscodeSettings,
    ) -> Option<SpeedLearning> {
        let start = EncodeStart {
            job,
            default,
            configured: settings.video.encoder_preset,
            others: self.transcodes.active_jobs().len(),
            forced,
        };
        let rule = self.config.transcoding().adaptive_presets();
        let plan = adaptive_presets::plan(rule, &self.encoder_speeds, start);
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
        let found = self.ffmpeg.as_ref();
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
            self.gpu.clone(),
            self.ffmpeg.as_ref().map(|found| found.ffmpeg.clone()),
        )
    }

    /// `MediaEncoder.SetFFmpegPath` at startup (blocking: runs
    /// `ffmpeg -version`): the binary from `startup_option`, the `encoding`
    /// configuration or `$PATH`; without one, and with the `Ffmpeg`
    /// fallback policy, a warning for the logs and the dashboard.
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
                self.encoder_speeds = Arc::new(EncoderSpeeds::open(&path, &host));
                self.ffmpeg = Some(found);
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
    /// tenth of a second) for the GPU backend (PLAN Phase 16).
    pub fn probe_gpu(&mut self) {
        self.gpu = match foxden_gpu::probe() {
            Ok(capabilities) => {
                tracing::info!(gpu = %capabilities, "Vulkan Video device found");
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
        let network = self.config.network();
        LocalNetwork::from_settings(
            &network.local_network_subnets,
            network.enable_i_pv4,
            network.enable_i_pv6,
        )
        .contains(address)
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
            metadata_language: server.preferred_metadata_language.clone(),
            chapters: ChapterSettings {
                dummy_duration_seconds: server.dummy_chapter_duration,
                ui_culture: server.ui_culture.clone(),
            },
            probe_hook: Some(probe_hook.clone()),
            change_hook: Some(change_hook.clone()),
            progress_hook: Some(progress_hook.clone()),
            local_providers: providers.local().to_vec(),
            content_types: content_type_overrides(&server),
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

/// Extracts each probed file's embedded text subtitles into the subtitle
/// cache, ADR 0021.
fn subtitle_extraction_hook(extractions: Arc<SubtitleExtractions>) -> ProbeHook {
    ProbeHook::new(move |probed| {
        let stored = extractions.store_probed(probed.item.as_uuid(), probed.path, probed.result);
        if let Err(error) = stored {
            tracing::warn!(file = %probed.path.display(), %error, "cannot extract subtitles");
        }
    })
}

/// The throttling and segment deletion settings, read from the `encoding`
/// configuration on every tick (Jellyfin's defaults for missing keys).
fn pacing_source(config: &Arc<ConfigStore>) -> PacingSource {
    let config = Arc::clone(config);
    Arc::new(move || EncodingSettings::read(&config).pacing())
}
