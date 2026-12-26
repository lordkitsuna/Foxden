//! `/Library/VirtualFolders` through the full HTTP shell.

use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;
use axum::body;
use axum::body::Body;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::Response;
use foxden_api::AppState;
use foxden_api::ConfigStore;
use foxden_api::ServerEnvironment;
use foxden_core::ServerIdentity;
use foxden_db::Database;
use foxden_db::NewDevice;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;
use tempfile::TempDir;
use tower::ServiceExt;
use uuid::Uuid;

struct Fixture {
    app: Router,
    state: AppState,
    dirs: TempDir,
    /// The media, apart from the server's folders (a library may not
    /// overlap them).
    media: TempDir,
}

impl Fixture {
    /// A media folder that exists, as a string.
    fn media(&self, name: &str) -> String {
        let path = self.media.path().join(name);
        std::fs::create_dir_all(&path).expect("media folder");
        path.to_string_lossy().into_owned()
    }
}

async fn add_user(pool: &PgPool, database: &Database, name: &str, admin: bool) {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, username, authentication_provider_id, password_reset_provider_id,
                            is_administrator)
         VALUES ($1, $2, 'Jellyfin.Server.Implementations.Users.DefaultAuthenticationProvider',
                 'Default', $3)",
    )
    .bind(id)
    .bind(name)
    .bind(admin)
    .execute(pool)
    .await
    .expect("user");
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
}

async fn fixture(pool: PgPool) -> Fixture {
    let dirs = tempfile::tempdir().expect("temp dir");
    let config = Arc::new(ConfigStore::open(dirs.path()).expect("config"));
    let mut server = (*config.server()).clone();
    server.is_startup_wizard_completed = true;
    config.save_server(server).expect("save");
    let database = Database::from_pool(pool.clone()).await.expect("database");
    add_user(&pool, &database, "admin", true).await;
    add_user(&pool, &database, "erin", false).await;
    let state = AppState::new(
        config,
        database,
        Arc::new(ServerIdentity::with_id(
            "0123456789abcdef0123456789abcdef".to_owned(),
        )),
        Arc::new(ServerEnvironment::for_dir(dirs.path())),
    );
    // The scan loop, as the server runs it (ends with the test runtime).
    let scans = Arc::clone(&state.scans);
    tokio::spawn(async move {
        scans
            .run(None, tokio_util::sync::CancellationToken::new())
            .await;
    });
    Fixture {
        app: foxden_server::app(state.clone(), &dirs.path().join("web")),
        state,
        dirs,
        media: tempfile::tempdir().expect("media dir"),
    }
}

async fn send(fixture: &Fixture, method: &str, uri: &str, body: Option<Value>) -> Response {
    send_as(fixture, "admin-token", method, uri, body).await
}

async fn send_as(
    fixture: &Fixture,
    token: &str,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> Response {
    let mut request = Request::builder().method(method).uri(uri).header(
        header::AUTHORIZATION,
        format!("MediaBrowser Token=\"{token}\""),
    );
    let body = match body {
        Some(json) => {
            request = request.header(header::CONTENT_TYPE, "application/json");
            Body::from(json.to_string())
        }
        None => Body::empty(),
    };
    fixture
        .app
        .clone()
        .oneshot(request.body(body).expect("request"))
        .await
        .expect("infallible")
}

async fn text(response: Response) -> String {
    let bytes = body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    String::from_utf8(bytes.to_vec()).expect("UTF-8")
}

async fn folders(fixture: &Fixture) -> Value {
    let response = send(fixture, "GET", "/Library/VirtualFolders", None).await;
    assert_eq!(response.status(), StatusCode::OK, "listed");
    serde_json::from_str(&text(response).await).expect("JSON")
}

/// Temporary paths need no escaping in a query (`/tmp/.tmpXXXX/...`).
fn encode(value: &str) -> &str {
    assert!(
        value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"/._,-".contains(&byte)),
        "plain path: {value}"
    );
    value
}

#[foxden_test_database::test]
async fn add_and_list(pool: PgPool) {
    let fixture = fixture(pool).await;
    let (first, second) = (fixture.media("b"), fixture.media("a"));
    let uri = format!(
        "/Library/VirtualFolders?name=Movies&collectionType=Movies&paths={}",
        encode(&format!("{first},{second}"))
    );
    let body = json!({"LibraryOptions": {"EnableRealtimeMonitor": true, "PathInfos": []}});
    let response = send(&fixture, "POST", &uri, Some(body)).await;
    assert_eq!(response.status(), StatusCode::NO_CONTENT, "added");
    let response = send(
        &fixture,
        "POST",
        "/Library/VirtualFolders?name=Shows&collectionType=1",
        None,
    )
    .await;
    assert_eq!(
        response.status(),
        StatusCode::NO_CONTENT,
        "added without a body"
    );

    let list = folders(&fixture).await;
    let movies = &list[0];
    assert_eq!(movies["Name"], "Movies", "name");
    assert_eq!(movies["CollectionType"], "movies", "type, case ignored");
    assert_eq!(
        movies["Locations"],
        json!([second, first]),
        "sorted locations"
    );
    assert_eq!(movies["RefreshStatus"], "Idle", "refresh state");
    assert_eq!(
        movies["ItemId"].as_str().map(str::len),
        Some(32),
        "id in N format"
    );
    assert!(
        movies.get("RefreshProgress").is_none(),
        "nulls are left out"
    );
    let options = &movies["LibraryOptions"];
    assert_eq!(options["EnableRealtimeMonitor"], true, "body option");
    assert_eq!(
        options["SeasonZeroDisplayName"], "Specials",
        "default option"
    );
    assert_eq!(
        options["PathInfos"],
        json!([{"Path": first}, {"Path": second}]),
        "paths from the query"
    );
    assert_eq!(list[1]["CollectionType"], "tvshows", "numeric type");

    let missing = send(
        &fixture,
        "POST",
        "/Library/VirtualFolders?name=X&paths=/nope",
        None,
    )
    .await;
    assert_eq!(
        missing.status(),
        StatusCode::BAD_REQUEST,
        "missing media folder"
    );
    let relative = send(
        &fixture,
        "POST",
        "/Library/VirtualFolders?name=X&paths=media",
        None,
    )
    .await;
    assert_eq!(
        relative.status(),
        StatusCode::BAD_REQUEST,
        "a relative media folder"
    );
    let no_name = send(&fixture, "POST", "/Library/VirtualFolders", None).await;
    assert_eq!(no_name.status(), StatusCode::BAD_REQUEST, "name required");
    let user = send_as(
        &fixture,
        "erin-token",
        "GET",
        "/Library/VirtualFolders",
        None,
    )
    .await;
    assert_eq!(user.status(), StatusCode::FORBIDDEN, "admins only");
}

#[foxden_test_database::test]
async fn rename_and_remove(pool: PgPool) {
    let fixture = fixture(pool).await;
    for name in ["Movies", "Shows"] {
        let uri = format!("/Library/VirtualFolders?name={name}");
        send(&fixture, "POST", &uri, None).await;
    }
    let id = folders(&fixture).await[0]["ItemId"].clone();
    let renamed = send(
        &fixture,
        "POST",
        "/Library/VirtualFolders/Name?name=Movies&newName=Films",
        None,
    )
    .await;
    assert_eq!(renamed.status(), StatusCode::NO_CONTENT, "renamed");
    assert_eq!(folders(&fixture).await[0]["ItemId"], id, "same id");

    let taken = send(
        &fixture,
        "POST",
        "/Library/VirtualFolders/Name?name=Films&newName=Shows",
        None,
    )
    .await;
    assert_eq!(taken.status(), StatusCode::CONFLICT, "taken");
    let expected = format!(
        "\"The media library already exists at {}.\"",
        fixture.dirs.path().join("root/default/Shows").display()
    );
    assert_eq!(text(taken).await, expected, "conflict message");
    let missing = send(
        &fixture,
        "POST",
        "/Library/VirtualFolders/Name?name=Nope&newName=X",
        None,
    )
    .await;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND, "unknown");
    assert_eq!(
        text(missing).await,
        "\"The media collection does not exist.\"",
        "message"
    );
    let blank = send(
        &fixture,
        "POST",
        "/Library/VirtualFolders/Name?name=Films",
        None,
    )
    .await;
    assert_eq!(blank.status(), StatusCode::BAD_REQUEST, "new name required");

    let removed = send(
        &fixture,
        "DELETE",
        "/Library/VirtualFolders?name=Films",
        None,
    )
    .await;
    assert_eq!(removed.status(), StatusCode::NO_CONTENT, "removed");
    let again = send(
        &fixture,
        "DELETE",
        "/Library/VirtualFolders?name=Films",
        None,
    )
    .await;
    assert_eq!(again.status(), StatusCode::NOT_FOUND, "already gone");
}

#[foxden_test_database::test]
async fn media_paths_and_options(pool: PgPool) {
    let fixture = fixture(pool).await;
    send(&fixture, "POST", "/Library/VirtualFolders?name=Music", None).await;
    let (first, second) = (fixture.media("one"), fixture.media("two"));
    let added = send(
        &fixture,
        "POST",
        "/Library/VirtualFolders/Paths",
        Some(json!({"Name": "Music", "PathInfo": {"Path": first}})),
    )
    .await;
    assert_eq!(added.status(), StatusCode::NO_CONTENT, "added by PathInfo");
    let added = send(
        &fixture,
        "POST",
        "/Library/VirtualFolders/Paths",
        Some(json!({"name": "Music", "path": second})),
    )
    .await;
    assert_eq!(
        added.status(),
        StatusCode::NO_CONTENT,
        "added by Path, names in any case"
    );
    let missing = send(
        &fixture,
        "POST",
        "/Library/VirtualFolders/Paths",
        Some(json!({"Name": "Music", "Path": "/nope"})),
    )
    .await;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND, "missing folder");
    let neither = send(
        &fixture,
        "POST",
        "/Library/VirtualFolders/Paths",
        Some(json!({"Name": "Music"})),
    )
    .await;
    assert_eq!(neither.status(), StatusCode::BAD_REQUEST, "no path");
    let uri = format!(
        "/Library/VirtualFolders/Paths?name=Music&path={}",
        encode(&first)
    );
    let removed = send(&fixture, "DELETE", &uri, None).await;
    assert_eq!(removed.status(), StatusCode::NO_CONTENT, "removed");
    let update = send(
        &fixture,
        "POST",
        "/Library/VirtualFolders/Paths/Update",
        Some(json!({"Name": "Music", "PathInfo": {"Path": second}})),
    )
    .await;
    assert_eq!(update.status(), StatusCode::NO_CONTENT, "update accepted");
    let update = send(
        &fixture,
        "POST",
        "/Library/VirtualFolders/Paths/Update",
        Some(json!({"Name": "Nope", "PathInfo": {"Path": second}})),
    )
    .await;
    assert_eq!(update.status(), StatusCode::NOT_FOUND, "unknown library");

    let music = folders(&fixture).await[0].clone();
    assert_eq!(music["Locations"], json!([second]), "one folder left");
    let body =
        json!({"Id": music["ItemId"], "LibraryOptions": {"PreferNonstandardArtistsTag": true}});
    let updated = send(
        &fixture,
        "POST",
        "/Library/VirtualFolders/LibraryOptions",
        Some(body),
    )
    .await;
    assert_eq!(updated.status(), StatusCode::NO_CONTENT, "options updated");
    let options = folders(&fixture).await[0]["LibraryOptions"].clone();
    assert_eq!(options["PreferNonstandardArtistsTag"], true, "stored");
    assert_eq!(
        options["PathInfos"],
        json!([{"Path": second}]),
        "folders kept"
    );
    let body = json!({"Id": Uuid::nil(), "LibraryOptions": {}});
    let unknown = send(
        &fixture,
        "POST",
        "/Library/VirtualFolders/LibraryOptions",
        Some(body),
    )
    .await;
    assert_eq!(unknown.status(), StatusCode::NOT_FOUND, "unknown id");
}

#[foxden_test_database::test]
async fn refresh_scans_the_libraries(pool: PgPool) {
    let fixture = fixture(pool.clone()).await;
    let folder = fixture.media("films");
    let movie = PathBuf::from(&folder).join("Heat (1995)/Heat (1995).mkv");
    std::fs::create_dir_all(movie.parent().expect("parent")).expect("movie folder");
    std::fs::write(&movie, "x").expect("movie file");
    let uri = format!(
        "/Library/VirtualFolders?name=Movies&collectionType=movies&paths={}",
        encode(&folder)
    );
    let added = send(&fixture, "POST", &uri, None).await;
    assert_eq!(added.status(), StatusCode::NO_CONTENT, "added");
    let user = send_as(&fixture, "erin-token", "POST", "/Library/Refresh", None).await;
    assert_eq!(user.status(), StatusCode::FORBIDDEN, "admins only");
    let refreshed = send(&fixture, "POST", "/Library/Refresh", None).await;
    assert_eq!(refreshed.status(), StatusCode::NO_CONTENT, "refreshed");
    let names: Vec<String> = sqlx::query_scalar("SELECT name FROM items WHERE kind = 'Movie'")
        .fetch_all(&pool)
        .await
        .expect("movies");
    assert_eq!(names, ["Heat"], "the scan ran before the answer");
    assert_eq!(
        folders(&fixture).await[0]["RefreshStatus"],
        "Idle",
        "idle again"
    );
}

/// A JSON answer.
async fn json_of(response: Response) -> Value {
    serde_json::from_str(&text(response).await).expect("JSON")
}

/// Jellyfin's id of "Scan Media Library".
const SCAN_TASK: &str = "7738148ffcd07979c7ceb148e06b3aed";

#[foxden_test_database::test]
async fn the_scan_task_runs_on_request(pool: PgPool) {
    let fixture = fixture(pool.clone()).await;
    let list = json_of(send(&fixture, "GET", "/ScheduledTasks", None).await).await;
    let scan = list
        .as_array()
        .expect("tasks")
        .iter()
        .find(|task| task["Id"] == SCAN_TASK)
        .expect("the scan task")
        .clone();
    assert_eq!(scan["Name"], "Scan Media Library", "{scan}");
    assert_eq!(scan["Key"], "RefreshLibrary");
    assert_eq!(scan["Category"], "Library");
    assert_eq!(scan["State"], "Idle");
    assert_eq!(
        scan["Triggers"],
        json!([{"Type": "IntervalTrigger", "IntervalTicks": 432_000_000_000_i64}]),
        "every 12 hours"
    );
    assert!(scan.get("LastExecutionResult").is_none(), "{scan}");
    let folder = fixture.media("films");
    let movie = PathBuf::from(&folder).join("Heat (1995)/Heat (1995).mkv");
    std::fs::create_dir_all(movie.parent().expect("parent")).expect("movie folder");
    std::fs::write(&movie, "x").expect("movie file");
    let uri = format!(
        "/Library/VirtualFolders?name=Movies&collectionType=movies&paths={}",
        encode(&folder)
    );
    assert_eq!(
        send(&fixture, "POST", &uri, None).await.status(),
        StatusCode::NO_CONTENT
    );
    let run = format!("/ScheduledTasks/Running/{SCAN_TASK}");
    assert_eq!(
        send(&fixture, "POST", &run, None).await.status(),
        StatusCode::NO_CONTENT
    );
    let task_uri = format!("/ScheduledTasks/{}", SCAN_TASK.to_uppercase());
    let mut result = Value::Null;
    for _ in 0..100 {
        let task = json_of(send(&fixture, "GET", &task_uri, None).await).await;
        if task["State"] == "Idle" && task.get("LastExecutionResult").is_some() {
            result = task["LastExecutionResult"].clone();
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(result["Status"], "Completed", "{result}");
    assert_eq!(result["Key"], "RefreshLibrary");
    let names: Vec<String> = sqlx::query_scalar("SELECT name FROM items WHERE kind = 'Movie'")
        .fetch_all(&pool)
        .await
        .expect("movies");
    assert_eq!(names, ["Heat"], "the task scanned");
    // Idle: nothing to cancel (Jellyfin's InvalidOperationException).
    let stop = send(&fixture, "DELETE", &run, None).await.status();
    assert_eq!(stop, StatusCode::INTERNAL_SERVER_ERROR);
    let triggers = format!("/ScheduledTasks/{SCAN_TASK}/Triggers");
    let daily = json!([{"Type": "DailyTrigger", "TimeOfDayTicks": 36_000_000_000_i64}]);
    let saved = send(&fixture, "POST", &triggers, Some(daily.clone()))
        .await
        .status();
    assert_eq!(saved, StatusCode::NO_CONTENT);
    let task = json_of(send(&fixture, "GET", &task_uri, None).await).await;
    assert_eq!(task["Triggers"], daily);
    let file = fixture
        .dirs
        .path()
        .join("config/ScheduledTasks/7738148f-fcd0-7979-c7ce-b148e06b3aed.js");
    assert!(file.exists(), "saved in the configuration folder");
    let broken = json!([{"Type": "WeeklyTrigger", "TimeOfDayTicks": 0}]);
    let rejected = send(&fixture, "POST", &triggers, Some(broken))
        .await
        .status();
    assert_eq!(rejected, StatusCode::BAD_REQUEST, "no day of week");
    let task = json_of(send(&fixture, "GET", &task_uri, None).await).await;
    assert_eq!(task["Triggers"], daily, "unchanged");
    let missing = send(&fixture, "GET", "/ScheduledTasks/nope", None)
        .await
        .status();
    assert_eq!(missing, StatusCode::NOT_FOUND);
    let user = send_as(&fixture, "erin-token", "GET", "/ScheduledTasks", None)
        .await
        .status();
    assert_eq!(user, StatusCode::FORBIDDEN, "administrators only");
}

/// Runs the task of this .NET type name and waits for its result.
async fn run_task(fixture: &Fixture, type_name: &str) -> Value {
    let id = foxden_core::md5_guid(type_name).simple().to_string();
    let run = format!("/ScheduledTasks/Running/{id}");
    assert_eq!(
        send(fixture, "POST", &run, None).await.status(),
        StatusCode::NO_CONTENT,
        "run"
    );
    let uri = format!("/ScheduledTasks/{id}");
    // Up to 30 s: a loaded machine (a scan beside the tests) needed more
    // than 5.
    for _ in 0..600 {
        let task = json_of(send(fixture, "GET", &uri, None).await).await;
        if task["State"] == "Idle" && task.get("LastExecutionResult").is_some() {
            return task;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("{type_name} did not finish");
}

#[foxden_test_database::test]
async fn cleanup_tasks_remove_old_files_and_entries(pool: PgPool) {
    let fixture = fixture(pool.clone()).await;
    let transcodes = fixture.dirs.path().join("cache/transcodes");
    std::fs::create_dir_all(transcodes.join("job")).expect("folder");
    let (old, new) = (transcodes.join("job/old.ts"), transcodes.join("new.ts"));
    std::fs::write(&old, "x").expect("old");
    std::fs::write(&new, "x").expect("new");
    let file = std::fs::File::options()
        .write(true)
        .open(&old)
        .expect("open");
    let two_days = std::time::Duration::from_secs(2 * 24 * 3600);
    file.set_modified(std::time::SystemTime::now() - two_days)
        .expect("aged");
    let task = run_task(
        &fixture,
        "Emby.Server.Implementations.ScheduledTasks.Tasks.DeleteTranscodeFileTask",
    )
    .await;
    assert_eq!(task["LastExecutionResult"]["Status"], "Completed", "{task}");
    assert_eq!(task["Name"], "Clean Transcode Directory");
    assert_eq!(task["Category"], "Maintenance");
    assert!(
        !old.exists() && !transcodes.join("job").exists(),
        "old file and emptied folder gone"
    );
    assert!(new.exists(), "a recent file stays");
    sqlx::query(
        "INSERT INTO activity_log (name, type, user_id, severity, date_created)
         VALUES ('old', 'X', '00000000-0000-0000-0000-000000000000', 'Information', now() - interval '40 days'),
                ('new', 'X', '00000000-0000-0000-0000-000000000000', 'Information', now())",
    )
    .execute(&pool)
    .await
    .expect("entries");
    let task = run_task(
        &fixture,
        "Emby.Server.Implementations.ScheduledTasks.Tasks.CleanActivityLogTask",
    )
    .await;
    assert_eq!(task["LastExecutionResult"]["Status"], "Completed", "{task}");
    let names: Vec<String> = sqlx::query_scalar("SELECT name FROM activity_log WHERE type = 'X'")
        .fetch_all(&pool)
        .await
        .expect("names");
    assert_eq!(names, ["new"], "30 days kept by default");
    let task = run_task(
        &fixture,
        "Emby.Server.Implementations.ScheduledTasks.Tasks.CleanupUserDataTask",
    )
    .await;
    assert_eq!(task["LastExecutionResult"]["Status"], "Completed", "{task}");
    assert_eq!(task["Name"], "User data cleanup task");
    assert_eq!(task["Triggers"][0]["Type"], "IntervalTrigger", "daily");
    let logs = json_of(send(&fixture, "GET", "/ScheduledTasks?isHidden=false", None).await).await;
    let description = logs
        .as_array()
        .expect("tasks")
        .iter()
        .find(|task| task["Key"] == "CleanLogFiles")
        .map(|task| task["Description"].clone());
    assert_eq!(
        description,
        Some(json!("Deletes log files that are more than 3 days old.")),
        "the retention filled in"
    );
}

#[foxden_test_database::test]
async fn a_full_scan_draws_the_splashscreen(pool: PgPool) {
    let fixture = fixture(pool).await;
    let shutdown = tokio_util::sync::CancellationToken::new();
    tokio::spawn(foxden_api::run_scheduled_tasks(
        fixture.state.clone(),
        shutdown.clone(),
    ));
    let folder = fixture.media("films");
    let movie = PathBuf::from(&folder).join("Heat (1995)");
    std::fs::create_dir_all(&movie).expect("movie folder");
    std::fs::write(movie.join("Heat (1995).mkv"), "x").expect("movie file");
    image::RgbImage::from_pixel(20, 30, image::Rgb([200, 0, 0]))
        .save(movie.join("poster.png"))
        .expect("poster");
    image::RgbImage::from_pixel(32, 18, image::Rgb([0, 0, 200]))
        .save(movie.join("backdrop.png"))
        .expect("backdrop");
    let uri = format!(
        "/Library/VirtualFolders?name=Movies&collectionType=movies&paths={}",
        encode(&folder)
    );
    assert_eq!(
        send(&fixture, "POST", &uri, None).await.status(),
        StatusCode::NO_CONTENT
    );
    let scan = run_task(
        &fixture,
        "Emby.Server.Implementations.ScheduledTasks.Tasks.RefreshMediaLibraryTask",
    )
    .await;
    assert_eq!(scan["LastExecutionResult"]["Status"], "Completed", "{scan}");
    let splash_id =
        foxden_core::md5_guid("Emby.Server.Implementations.Library.SplashscreenPostScanTask")
            .simple()
            .to_string();
    let mut splash = Value::Null;
    for _ in 0..600 {
        let hidden =
            json_of(send(&fixture, "GET", "/ScheduledTasks?isHidden=true", None).await).await;
        splash = hidden
            .as_array()
            .expect("tasks")
            .iter()
            .find(|task| task["Id"] == splash_id.as_str())
            .expect("the hidden splashscreen task")
            .clone();
        if splash["State"] == "Idle" && splash.get("LastExecutionResult").is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(
        splash["LastExecutionResult"]["Status"], "Completed",
        "{splash}"
    );
    assert_eq!(splash["IsHidden"], true, "{splash}");
    assert_eq!(splash["Category"], "Library", "{splash}");
    let drawn = fixture
        .state
        .environment
        .paths
        .data_dir
        .join("splashscreen.png");
    let image = image::open(&drawn).expect("a PNG splashscreen");
    assert_eq!((image.width(), image.height()), (1920, 1080), "full size");
    let shown = json_of(send(&fixture, "GET", "/ScheduledTasks?isHidden=false", None).await).await;
    assert!(
        shown
            .as_array()
            .expect("tasks")
            .iter()
            .all(|task| task["Id"] != splash_id.as_str()),
        "not among the visible tasks"
    );
    shutdown.cancel();
}

/// Routing ignores case: `branding` in any case reaches the literal
/// `Branding` routes (the update keeps the uploaded splashscreen).
#[foxden_test_database::test]
async fn branding_configuration_in_any_case(pool: PgPool) {
    let fixture = fixture(pool).await;
    let mut branding = (*fixture.state.config.branding()).clone();
    branding.splashscreen_location = Some("/data/upload.png".to_owned());
    fixture.state.config.save_branding(branding).expect("saves");
    let update = json!({"LoginDisclaimer": "Hi"});
    let response = send(
        &fixture,
        "POST",
        "/System/Configuration/branding",
        Some(update),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    let response = send(&fixture, "GET", "/system/configuration/BRANDING", None).await;
    assert_eq!(response.status(), StatusCode::OK);
    let branding = json_of(response).await;
    assert_eq!(branding["LoginDisclaimer"], "Hi", "{branding}");
    assert_eq!(branding["SplashscreenLocation"], "/data/upload.png", "kept");
    let response = send(&fixture, "GET", "/System/Configuration/Encoding", None).await;
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "other keys still reach {{key}}"
    );
}

/// A media folder may neither hold nor lie in the server's own folders
/// (data, config, cache, log, transcode, trickplay): the server writes to
/// and empties those (ADR 0070).
#[foxden_test_database::test]
async fn media_folders_stay_apart_from_the_servers(pool: PgPool) {
    let fixture = fixture(pool).await;
    send(&fixture, "POST", "/Library/VirtualFolders?name=Music", None).await;
    let data = fixture.dirs.path().to_path_buf();
    let inside_cache = data.join("cache").join("music");
    std::fs::create_dir_all(&inside_cache).expect("a folder in the cache");
    for refused in [&data, &inside_cache, &data.join("data").join("trickplay")] {
        std::fs::create_dir_all(refused).expect("the folder");
        let path = refused.to_string_lossy().into_owned();
        let uri = format!(
            "/Library/VirtualFolders?name=Films&collectionType=movies&paths={}",
            encode(&path)
        );
        let added = send(&fixture, "POST", &uri, None).await;
        assert_eq!(
            added.status(),
            StatusCode::BAD_REQUEST,
            "{path} as a new library's folder"
        );
        let added = send(
            &fixture,
            "POST",
            "/Library/VirtualFolders/Paths",
            Some(json!({"Name": "Music", "PathInfo": {"Path": path}})),
        )
        .await;
        assert_eq!(
            added.status(),
            StatusCode::BAD_REQUEST,
            "{path} added to a library"
        );
    }
    #[cfg(unix)]
    {
        let link = fixture.media.path().join("link");
        std::os::unix::fs::symlink(&inside_cache, &link).expect("a link");
        let added = send(
            &fixture,
            "POST",
            "/Library/VirtualFolders/Paths",
            Some(json!({"Name": "Music", "PathInfo": {"Path": link.to_string_lossy()}})),
        )
        .await;
        assert_eq!(
            added.status(),
            StatusCode::BAD_REQUEST,
            "a link into the cache"
        );
    }
    let fine = fixture.media("music");
    let added = send(
        &fixture,
        "POST",
        "/Library/VirtualFolders/Paths",
        Some(json!({"Name": "Music", "PathInfo": {"Path": fine}})),
    )
    .await;
    assert_eq!(
        added.status(),
        StatusCode::NO_CONTENT,
        "a folder of its own"
    );
}
