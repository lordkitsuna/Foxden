//! Shared fixture for the item route tests: a root, a user root, the
//! libraries "Movies" and "Kids", an administrator, a user limited to
//! Kids and an API key.

#![allow(dead_code, reason = "each test binary uses a subset")]

pub mod query_counter;

use std::path::Path;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;

use axum::Router;
use axum::body;
use axum::body::Body;
use axum::http::Method;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::Response;
use jf_api::AppState;
use jf_api::ConfigStore;
use jf_api::ServerEnvironment;
use jf_core::FileData;
use jf_core::Item;
use jf_core::ItemId;
use jf_core::ItemKind;
use jf_core::Library;
use jf_core::LibraryOptions;
use jf_core::LibraryType;
use jf_core::MediaType;
use jf_core::PathCase;
use jf_core::ServerIdentity;
use jf_db::Database;
use jf_db::ItemKeyframes;
use jf_db::ItemMedia;
use jf_db::NewDevice;
use jf_model::generated::objects::BaseItemDtoQueryResult;
use jf_model::generated::objects::UserItemDataDto;
use jf_probe::ProbedFile;
use jf_probe::ProbedItem;
use serde_json::Value;
use sqlx::PgPool;
use tempfile::TempDir;
use tower::ServiceExt;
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
    pub transcodes: Arc<jf_media::transcode_manager::TranscodeManager>,
    /// The app's learned encoder speeds.
    pub encoder_speeds: Arc<jf_media::encoder_speeds::EncoderSpeeds>,
    /// The app's scan coordinator (its loop does not run in tests).
    pub scans: Arc<jf_library::scan::ScanCoordinator>,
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
         VALUES ($1, $2, 'Default', 'Default', $3, $3)",
    )
    .bind(id)
    .bind(name)
    .bind(folders.is_none())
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

/// jellyfin-ffmpeg from `JELLYFIN_FFMPEG_DIR` or the tools folder.
pub fn real_ffmpeg() -> Option<jf_media::ffmpeg_binary::FfmpegBinary> {
    let dir = std::env::var_os("JELLYFIN_FFMPEG_DIR").map_or_else(
        || std::path::PathBuf::from("/home/claude/tools/jellyfin-ffmpeg"),
        std::path::PathBuf::from,
    );
    let ffmpeg = dir.join("ffmpeg");
    if !ffmpeg.exists() {
        return None;
    }
    let found = jf_media::ffmpeg_binary::FfmpegBinary::find(Some(&ffmpeg.to_string_lossy()), None);
    Some(found.expect("jellyfin-ffmpeg is valid"))
}

/// Which ffmpeg the fixture's server has.
enum FfmpegSetup {
    /// One that was found but cannot run (no test depends on an ffmpeg
    /// on `$PATH`).
    Pretend,
    Missing,
    Real(jf_media::ffmpeg_binary::FfmpegBinary),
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
    match ffmpeg {
        FfmpegSetup::Pretend => with_ffmpeg_found(&mut state),
        FfmpegSetup::Missing => {}
        FfmpegSetup::Real(binary) => {
            state.ffmpeg = Some(binary);
            let timings = jf_media::transcode_manager::TranscodeTimings {
                progressive_ping: std::time::Duration::from_millis(1500),
                hls_ping: std::time::Duration::from_millis(1500),
                delete_delay: std::time::Duration::from_millis(50),
                ..jf_media::transcode_manager::TranscodeTimings::default()
            };
            let settings = Arc::new(jf_media::job_pacing::PacingSettings::default);
            state.transcodes = Arc::new(
                jf_media::transcode_manager::TranscodeManager::new_with_timings(settings, timings),
            );
        }
    }
    let transcodes = Arc::clone(&state.transcodes);
    let encoder_speeds = Arc::clone(&state.encoder_speeds);
    let scans = Arc::clone(&state.scans);
    Fixture {
        app: jf_api::api_router(state),
        config,
        database,
        _dirs: dirs,
        data_path,
        transcodes,
        encoder_speeds,
        scans,
        movies,
        kids,
        heat,
        alien,
        bluey,
        users: [admin, erin],
    }
}

/// As if startup had found an ffmpeg: transcodes are offered.
pub fn with_ffmpeg_found(state: &mut AppState) {
    state.ffmpeg = Some(jf_media::ffmpeg_binary::FfmpegBinary {
        ffmpeg: "/nonexistent/jellyfin-ffmpeg".into(),
        ffprobe: "/nonexistent/jellyfin-ffprobe".into(),
        version: vec![7, 1, 4],
        pause_key_supported: true,
        bitstream_options: jf_media::bitstream_options::BitstreamOptions::all(),
        tonemapx_supported: true,
    });
}

pub async fn get(fixture: &Fixture, token: &str, uri: &str) -> (StatusCode, String) {
    send(fixture, Method::GET, token, uri, None).await
}

pub async fn post(fixture: &Fixture, token: &str, uri: &str, body: &Value) -> (StatusCode, String) {
    send(fixture, Method::POST, token, uri, Some(body)).await
}

pub async fn send(
    fixture: &Fixture,
    method: Method,
    token: &str,
    uri: &str,
    json: Option<&Value>,
) -> (StatusCode, String) {
    let mut builder = Request::builder().method(method).uri(uri).header(
        header::AUTHORIZATION,
        format!("MediaBrowser Token=\"{token}\""),
    );
    let body = match json {
        Some(json) => {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            Body::from(json.to_string())
        }
        None => Body::empty(),
    };
    let request = builder.body(body).expect("request");
    let response: Response = fixture
        .app
        .clone()
        .oneshot(request)
        .await
        .expect("infallible");
    let status = response.status();
    let bytes = body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    (status, String::from_utf8(bytes.to_vec()).expect("UTF-8"))
}

/// The result of a 200 list, checked against the wire model.
pub async fn list(fixture: &Fixture, token: &str, uri: &str) -> Value {
    let (status, body) = get(fixture, token, uri).await;
    assert_eq!(status, StatusCode::OK, "{uri}: {body}");
    serde_json::from_str::<BaseItemDtoQueryResult>(&body).expect("a BaseItemDtoQueryResult");
    serde_json::from_str(&body).expect("JSON")
}

pub fn names(result: &Value) -> Vec<&str> {
    result["Items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|item| item["Name"].as_str().expect("name"))
        .collect()
}

/// A 200 user data response, checked against the wire model.
pub async fn user_data(fixture: &Fixture, token: &str, uri: &str, update: Option<&Value>) -> Value {
    let (status, body) = match update {
        Some(update) => post(fixture, token, uri, update).await,
        None => get(fixture, token, uri).await,
    };
    assert_eq!(status, StatusCode::OK, "{uri}: {body}");
    serde_json::from_str::<UserItemDataDto>(&body).expect("a UserItemDataDto");
    serde_json::from_str(&body).expect("JSON")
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

/// A 640x360 MPEG-2 + 5.1 AC-3 Matroska file of `seconds`.
pub fn make_source(folder: &Path, seconds: u32) -> PathBuf {
    make_coded_source(folder, seconds, &["-c:v", "mpeg2video", "-q:v", "5"])
}

/// A 640x360 Matroska file of `seconds` with the video encoded by
/// `video_options` (ffmpeg options) and 5.1 AC-3 audio.
pub fn make_coded_source(folder: &Path, seconds: u32, video_options: &[&str]) -> PathBuf {
    let tools = std::env::var_os("JELLYFIN_FFMPEG_DIR").map_or_else(
        || PathBuf::from("/home/claude/tools/jellyfin-ffmpeg"),
        PathBuf::from,
    );
    let path = folder.join("source.mkv");
    let video = format!("testsrc2=size=640x360:rate=25:duration={seconds}");
    let audio = format!(
        "sine=frequency=440:duration={seconds},pan=5.1|c0=c0|c1=c0|c2=c0|c3=c0|c4=c0|c5=c0"
    );
    let status = Command::new(tools.join("ffmpeg"))
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(["-f", "lavfi", "-i", &video, "-f", "lavfi", "-i", &audio])
        .args(video_options)
        .args(["-c:a", "ac3"])
        .arg(&path)
        .status()
        .expect("ffmpeg runs");
    assert!(status.success(), "the source is made");
    path
}

/// Heat as the file at `path`.
pub async fn store_as_heat(f: &Fixture, path: &Path) {
    let probe = jf_probe::probe_file(path).expect("probe");
    let file = ProbedFile {
        item: ProbedItem::Video,
        video_type: None,
        path,
    };
    let info = jf_probe::media_info(&probe, &file);
    let mut heat = f.heat.clone();
    heat.media_type = Some(MediaType::Video);
    heat.path = Some(path.to_string_lossy().into_owned());
    heat.run_time_ticks = info.run_time_ticks;
    heat.file = Some(FileData {
        container: info.container.clone(),
        size: info.size,
        total_bitrate: info.bitrate,
        ..FileData::default()
    });
    f.database.items().save(&heat).await.expect("heat");
    let media = ItemMedia {
        item: heat.id,
        streams: info.streams,
        chapters: Vec::new(),
        attachments: Vec::new(),
    };
    let items = f.database.items();
    items.save_media(&[&media]).await.expect("media");
    let keyframes = ItemKeyframes {
        item: heat.id,
        keyframes: probe.keyframes.clone(),
    };
    items
        .save_keyframes(&[&keyframes])
        .await
        .expect("keyframes");
}
