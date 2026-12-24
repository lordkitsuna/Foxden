//! The fixture: a root, a user root, the libraries "Movies" and "Kids",
//! an administrator, a user limited to Kids and an API key, and builders
//! of more items and libraries.

use axum::Router;
use foxden_api::AppState;
use foxden_api::ConfigStore;
use foxden_api::ServerEnvironment;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::Library;
use foxden_core::LibraryOptions;
use foxden_core::LibraryType;
use foxden_core::MediaType;
use foxden_core::PathCase;
use foxden_core::ServerIdentity;
use foxden_db::Database;
use foxden_db::NewDevice;
use foxden_media::gpu_backend::GpuAvailability;
use sqlx::PgPool;
use std::sync::Arc;
use tempfile::TempDir;
use uuid::Uuid;

pub const SERVER_ID: &str = "0123456789abcdef0123456789abcdef";

pub struct Fixture {
    pub app: Router,
    /// The server configuration the app reads.
    pub config: Arc<ConfigStore>,
    pub database: Database,
    _dirs: TempDir,
    /// Jellyfin's `DataPath` (the subtitle cache is below it).
    pub data_path: std::path::PathBuf,
    /// The app's ffmpeg jobs.
    pub transcodes: Arc<foxden_media::transcode_manager::TranscodeManager>,
    /// The app's learned encoder speeds.
    pub encoder_speeds: Arc<foxden_media::encoder_speeds::EncoderSpeeds>,
    /// The app's scan coordinator (its loop does not run in tests).
    pub scans: Arc<foxden_library::scan::ScanCoordinator>,
    /// The app's sessions and their sockets (stand-ins attach here).
    pub sessions: Arc<foxden_api::SessionRegistry>,
    pub session_sockets: Arc<foxden_api::SessionSockets>,
    /// The app's server events (ADR 0061).
    pub events: Arc<foxden_api::EventHub>,
    /// The app's state, for its background tasks.
    pub state: AppState,
    /// The server probed a GPU and found one.
    pub gpu_found: bool,
    pub movies: Item,
    pub kids: Item,
    pub heat: Item,
    pub alien: Item,
    pub bluey: Item,
    /// The administrator and erin.
    pub users: [Uuid; 2],
}

pub fn item(kind: ItemKind, path: &str, name: &str, parent: Option<&Item>) -> Item {
    let id = ItemId::from_key(kind, path, "/data", PathCase::Sensitive).expect("has a type");
    let mut item = Item::new(id, kind, name);
    item.path = Some(path.to_owned());
    item.names.sort_name = name.to_lowercase();
    item.links.parent_id = parent.map(|parent| parent.id);
    item.links.top_parent_id = parent.and_then(|parent| parent.links.top_parent_id);
    item.is_folder = !matches!(kind, ItemKind::Movie);
    if kind == ItemKind::Movie {
        item.media_type = Some(MediaType::Video);
    }
    item
}

/// Root → user root → libraries "Movies" (Heat 1995, Alien 1979) and
/// "Kids" (Bluey), with ancestors and library rows.
pub async fn save_tree(database: &Database) -> [Item; 5] {
    let root = item(ItemKind::AggregateFolder, "/data/root", "root", None);
    let user_root = item(
        ItemKind::UserRootFolder,
        "/data/root/default",
        "Media Folders",
        Some(&root),
    );
    let mut libraries = Vec::new();
    for (name, library_type) in [
        ("Movies", LibraryType::Movies),
        ("Kids", LibraryType::Mixed),
    ] {
        let path = format!("/data/root/default/{name}");
        let mut folder = item(ItemKind::CollectionFolder, &path, name, Some(&user_root));
        folder.links.top_parent_id = Some(folder.id);
        let library = Library {
            id: folder.id,
            name: name.to_owned(),
            library_type: Some(library_type),
            options: LibraryOptions::default(),
        };
        database
            .libraries()
            .insert(&library)
            .await
            .expect("library");
        libraries.push(folder);
    }
    let [movies, kids] = <[Item; 2]>::try_from(libraries).expect("two libraries");
    let mut heat = item(ItemKind::Movie, "/movies/Heat.mkv", "Heat", Some(&movies));
    heat.dates.production_year = Some(1995);
    heat.run_time_ticks = Some(1000);
    heat.overview = Some("A heist goes wrong.".to_owned());
    heat.values.genres = vec!["Crime".to_owned()];
    let mut alien = item(ItemKind::Movie, "/movies/Alien.mkv", "Alien", Some(&movies));
    alien.dates.production_year = Some(1979);
    let bluey = item(ItemKind::Movie, "/kids/Bluey.mkv", "Bluey", Some(&kids));
    let items = database.items();
    for saved in [&root, &user_root, &movies, &kids, &heat, &alien, &bluey] {
        items.save(saved).await.expect("item");
    }
    items
        .set_ancestors(user_root.id, &[root.id])
        .await
        .expect("ancestors");
    for library in [&movies, &kids] {
        items
            .set_ancestors(library.id, &[user_root.id, root.id])
            .await
            .expect("ancestors");
    }
    for (movie, library) in [(&heat, &movies), (&alien, &movies), (&bluey, &kids)] {
        items
            .set_ancestors(movie.id, &[library.id, user_root.id, root.id])
            .await
            .expect("ancestors");
    }
    [movies, kids, heat, alien, bluey]
}

/// A user with a token `<name>-token`; `folders` limits the libraries.
pub async fn add_user(
    pool: &PgPool,
    database: &Database,
    name: &str,
    folders: Option<&[&Item]>,
) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, username, authentication_provider_id, password_reset_provider_id,
                            is_administrator, enable_all_folders)
         VALUES ($1, $2, $4, 'Default', $3, $3)",
    )
    .bind(id)
    .bind(name)
    .bind(folders.is_none())
    .bind(foxden_auth::DEFAULT_AUTHENTICATION_PROVIDER)
    .execute(pool)
    .await
    .expect("user");
    if let Some(folders) = folders {
        let ids: Vec<String> = folders.iter().map(|item| item.id.to_string()).collect();
        sqlx::query("INSERT INTO user_preferences (user_id, kind, values) VALUES ($1, 'EnabledFolders', $2)")
            .bind(id)
            .bind(ids)
            .execute(pool)
            .await
            .expect("folders");
    }
    let token = format!("{name}-token");
    let device_id = format!("{name}-dev");
    database
        .devices()
        .create(&NewDevice {
            user_id: id,
            access_token: &token,
            app_name: "Test",
            app_version: "1",
            device_name: "Bench",
            device_id: &device_id,
        })
        .await
        .expect("device");
    id
}

pub async fn fixture(pool: PgPool) -> Fixture {
    // Boxed: the setup future is large (clippy `large_futures`).
    Box::pin(build_fixture(pool, FfmpegSetup::Pretend)).await
}

/// The fixture of a server that found no ffmpeg at startup.
pub async fn fixture_without_ffmpeg(pool: PgPool) -> Fixture {
    Box::pin(build_fixture(pool, FfmpegSetup::Missing)).await
}

/// The fixture of a server with the real jellyfin-ffmpeg and short ping
/// timeouts and delays; `None` when jellyfin-ffmpeg is not installed.
pub async fn fixture_with_real_ffmpeg(pool: PgPool) -> Option<Fixture> {
    let binary = real_ffmpeg()?;
    Some(Box::pin(build_fixture(pool, FfmpegSetup::Real(binary))).await)
}

/// The fixture of a server that found no ffmpeg but a Vulkan Video
/// device at startup (transcodes only the GPU takes); `None` without a
/// device, which `FOXDEN_REQUIRE_GPU` turns into a failure.
pub async fn fixture_with_gpu_only(pool: PgPool) -> Option<Fixture> {
    let fixture = Box::pin(build_fixture(pool, FfmpegSetup::MissingWithGpu)).await;
    fixture.gpu_found.then_some(fixture)
}

/// The fixture of a server with the real jellyfin-ffmpeg and a Vulkan
/// Video device; `None` without either.
pub async fn fixture_with_gpu_and_ffmpeg(pool: PgPool) -> Option<Fixture> {
    let binary = real_ffmpeg()?;
    let fixture = Box::pin(build_fixture(pool, FfmpegSetup::RealWithGpu(binary))).await;
    fixture.gpu_found.then_some(fixture)
}

/// jellyfin-ffmpeg from `JELLYFIN_FFMPEG_DIR` or the tools folder.
pub fn real_ffmpeg() -> Option<foxden_media::ffmpeg_binary::FfmpegBinary> {
    let dir = std::path::PathBuf::from(std::env::var_os("JELLYFIN_FFMPEG_DIR")?);
    let ffmpeg = dir.join("ffmpeg");
    if !ffmpeg.exists() {
        return None;
    }
    let found =
        foxden_media::ffmpeg_binary::FfmpegBinary::find(Some(&ffmpeg.to_string_lossy()), None);
    Some(found.expect("jellyfin-ffmpeg is valid"))
}

/// Which ffmpeg the fixture's server has.
enum FfmpegSetup {
    /// One that was found but cannot run (no test depends on an ffmpeg
    /// on `$PATH`).
    Pretend,
    Missing,
    /// None, and the GPU probed as at startup.
    MissingWithGpu,
    Real(foxden_media::ffmpeg_binary::FfmpegBinary),
    /// The real one, and the GPU probed as at startup.
    RealWithGpu(foxden_media::ffmpeg_binary::FfmpegBinary),
}

async fn build_fixture(pool: PgPool, ffmpeg: FfmpegSetup) -> Fixture {
    let dirs = tempfile::tempdir().expect("temp dir");
    let config = Arc::new(ConfigStore::open(dirs.path()).expect("config"));
    let mut server = (*config.server()).clone();
    server.is_startup_wizard_completed = true;
    config.save_server(server).expect("save");
    let database = Database::from_pool(pool.clone()).await.expect("database");
    let [movies, kids, heat, alien, bluey] = save_tree(&database).await;
    let admin = add_user(&pool, &database, "admin", None).await;
    let erin = add_user(&pool, &database, "erin", Some(&[&kids])).await;
    database
        .api_keys()
        .create("Script", "key-token")
        .await
        .expect("key");
    let environment = Arc::new(ServerEnvironment::for_dir(dirs.path()));
    let data_path = environment.paths.internal_data_dir();
    let mut state = AppState::new(
        Arc::clone(&config),
        database.clone(),
        Arc::new(ServerIdentity::with_id(SERVER_ID.to_owned())),
        environment,
    );
    let gpu_found = matches!(
        ffmpeg,
        FfmpegSetup::MissingWithGpu | FfmpegSetup::RealWithGpu(_)
    ) && probe_gpu(&mut state);
    set_up_ffmpeg(&mut state, ffmpeg);
    let transcodes = Arc::clone(&state.media.transcodes);
    let encoder_speeds = Arc::clone(&state.media.encoder_speeds);
    let scans = Arc::clone(&state.scans);
    let sessions = Arc::clone(&state.sessions);
    let session_sockets = Arc::clone(&state.session_sockets);
    let events = Arc::clone(&state.events);
    Fixture {
        app: foxden_api::api_router(state.clone()),
        state,
        config,
        database,
        _dirs: dirs,
        data_path,
        transcodes,
        encoder_speeds,
        scans,
        sessions,
        session_sockets,
        events,
        movies,
        kids,
        heat,
        alien,
        bluey,
        users: [admin, erin],
        gpu_found,
    }
}

/// Probes the GPU as startup does; whether a device was found.
fn probe_gpu(state: &mut AppState) -> bool {
    state.probe_gpu();
    match &state.media.gpu {
        GpuAvailability::Found(_) => true,
        GpuAvailability::Missing(reason) => {
            assert!(
                std::env::var_os("FOXDEN_REQUIRE_GPU").is_none(),
                "FOXDEN_REQUIRE_GPU is set, but: {reason}"
            );
            eprintln!("skipped: {reason}");
            false
        }
    }
}

/// The fixture's ffmpeg, and short job timings for a real one.
fn set_up_ffmpeg(state: &mut AppState, ffmpeg: FfmpegSetup) {
    match ffmpeg {
        FfmpegSetup::Pretend => with_ffmpeg_found(state),
        FfmpegSetup::Missing | FfmpegSetup::MissingWithGpu => {}
        FfmpegSetup::Real(binary) | FfmpegSetup::RealWithGpu(binary) => {
            state.media.ffmpeg = Some(binary);
            let timings = foxden_media::transcode_manager::TranscodeTimings {
                progressive_ping: std::time::Duration::from_millis(1500),
                hls_ping: std::time::Duration::from_millis(1500),
                delete_delay: std::time::Duration::from_millis(50),
                ..foxden_media::transcode_manager::TranscodeTimings::default()
            };
            let settings = Arc::new(foxden_media::job_pacing::PacingSettings::default);
            state.media.transcodes = Arc::new(
                foxden_media::transcode_manager::TranscodeManager::new_with_timings(
                    settings, timings,
                ),
            );
        }
    }
}

/// As if startup had found an ffmpeg: transcodes are offered.
pub fn with_ffmpeg_found(state: &mut AppState) {
    state.media.ffmpeg = Some(foxden_media::ffmpeg_binary::FfmpegBinary {
        ffmpeg: "/nonexistent/jellyfin-ffmpeg".into(),
        ffprobe: "/nonexistent/jellyfin-ffprobe".into(),
        version: vec![7, 1, 4],
        pause_key_supported: true,
        bitstream_options: foxden_media::bitstream_options::BitstreamOptions::all(),
        tonemapx_supported: true,
    });
}

/// "Bluey Show" in Kids: a series with two episodes in its folder, saved
/// with their ancestors.
pub async fn add_show(f: &Fixture) -> (Item, Vec<Item>) {
    let mut series = item(
        ItemKind::Series,
        "/kids/Bluey Show",
        "Bluey Show",
        Some(&f.kids),
    );
    series.run_time_ticks = Some(200);
    let mut episodes = Vec::new();
    for number in 1..=2 {
        let path = format!("/kids/Bluey Show/E{number}.mkv");
        let mut episode = item(
            ItemKind::Episode,
            &path,
            &format!("E{number}"),
            Some(&series),
        );
        episode.is_folder = false;
        episode.links.series_id = Some(series.id);
        episode.run_time_ticks = Some(100);
        episodes.push(episode);
    }
    let items = f.database.items();
    let root_ancestors = items.ancestors(f.kids.id).await.expect("ancestors");
    items.save(&series).await.expect("series");
    let mut series_ancestors = vec![f.kids.id];
    series_ancestors.extend(root_ancestors);
    items
        .set_ancestors(series.id, &series_ancestors)
        .await
        .expect("ancestors");
    let mut episode_ancestors = vec![series.id];
    episode_ancestors.extend(series_ancestors);
    for episode in &episodes {
        items.save(episode).await.expect("episode");
        items
            .set_ancestors(episode.id, &episode_ancestors)
            .await
            .expect("ancestors");
    }
    (series, episodes)
}

/// Saves `child` under `parent` with its ancestors.
pub async fn save_under(f: &Fixture, child: &Item, parent: &Item) {
    let items = f.database.items();
    let mut ancestors = items.ancestors(parent.id).await.expect("ancestors");
    ancestors.insert(0, parent.id);
    items.save(child).await.expect("saves");
    items
        .set_ancestors(child.id, &ancestors)
        .await
        .expect("ancestors");
}

/// A library of `library_type` under the user root.
pub async fn add_library(f: &Fixture, name: &str, library_type: LibraryType) -> Item {
    let items = f.database.items();
    let user_root_id = items.ancestors(f.movies.id).await.expect("ancestors")[0];
    let user_root = items
        .get(user_root_id)
        .await
        .expect("reads")
        .expect("the user root");
    let path = format!("/data/root/default/{name}");
    let mut folder = item(ItemKind::CollectionFolder, &path, name, Some(&user_root));
    folder.links.top_parent_id = Some(folder.id);
    f.database
        .libraries()
        .insert(&Library {
            id: folder.id,
            name: name.to_owned(),
            library_type: Some(library_type),
            options: LibraryOptions::default(),
        })
        .await
        .expect("library");
    save_under(f, &folder, &user_root).await;
    folder
}
