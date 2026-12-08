//! Storage, logs, restart and shutdown through the full HTTP shell.

use std::fs;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body;
use axum::body::Body;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::Response;
use jf_api::AppState;
use jf_api::ConfigStore;
use jf_api::ServerEnvironment;
use jf_core::ServerIdentity;
use jf_db::Database;
use jf_db::NewDevice;
use serde_json::Value;
use sqlx::PgPool;
use tempfile::TempDir;
use tower::ServiceExt;
use uuid::Uuid;

struct Fixture {
    app: Router,
    environment: Arc<ServerEnvironment>,
    dirs: TempDir,
}

async fn add_user(pool: &PgPool, database: &Database, name: &str, admin: bool) {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, username, authentication_provider_id, password_reset_provider_id, is_administrator)
         VALUES ($1, $2, 'Default', 'Default', $3)",
    )
    .bind(id)
    .bind(name)
    .bind(admin)
    .execute(pool)
    .await
    .expect("user");
    database
        .devices()
        .create(&NewDevice {
            user_id: id,
            access_token: name,
            app_name: "Test",
            app_version: "1",
            device_name: "Bench",
            device_id: name,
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
    add_user(&pool, &database, "user", false).await;
    let environment = Arc::new(ServerEnvironment::for_dir(dirs.path()));
    environment.paths.create_dirs().expect("folders");
    let state = AppState::new(
        config,
        database,
        Arc::new(ServerIdentity::with_id(
            "0123456789abcdef0123456789abcdef".to_owned(),
        )),
        Arc::clone(&environment),
    );
    Fixture {
        app: jf_server::app(
            state,
            &jf_server::WebFolders::below(&dirs.path().join("web")),
        ),
        environment,
        dirs,
    }
}

async fn send(fixture: &Fixture, method: &str, uri: &str, token: Option<&str>) -> Response {
    let mut request = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        request = request.header("Authorization", format!("MediaBrowser Token=\"{token}\""));
    }
    let request = request.body(Body::empty()).expect("request");
    fixture
        .app
        .clone()
        .oneshot(request)
        .await
        .expect("infallible")
}

async fn text(response: Response) -> String {
    let bytes = body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    String::from_utf8(bytes.to_vec()).expect("UTF-8")
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn storage_needs_an_admin(pool: PgPool) {
    let fixture = fixture(pool).await;
    let denied = send(&fixture, "GET", "/System/Info/Storage", Some("user")).await;
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
    let response = send(&fixture, "GET", "/System/Info/Storage", Some("admin")).await;
    assert_eq!(response.status(), StatusCode::OK);
    let storage: Value = serde_json::from_str(&text(response).await).expect("JSON");
    assert!(
        storage["ProgramDataFolder"]["FreeSpace"]
            .as_i64()
            .is_some_and(|free| free >= 0)
    );
    assert!(storage["ProgramDataFolder"]["StorageType"].is_string());
    assert_eq!(
        storage["ImageCacheFolder"]["FreeSpace"], -1,
        "not created yet"
    );
    assert!(storage["ImageCacheFolder"].get("StorageType").is_none());
    assert!(
        storage["TranscodingTempFolder"]["FreeSpace"]
            .as_i64()
            .is_some_and(|free| free >= 0)
    );
    assert_eq!(storage["Libraries"], Value::Array(Vec::new()));
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn logs_list_and_download(pool: PgPool) {
    let fixture = fixture(pool).await;
    let log_dir = fixture.dirs.path().join("log");
    fs::write(log_dir.join("log_20261119.log"), "line one\n").expect("log");

    let response = send(&fixture, "GET", "/System/Logs", Some("admin")).await;
    let list: Value = serde_json::from_str(&text(response).await).expect("JSON");
    assert_eq!(list[0]["Name"], "log_20261119.log");
    assert_eq!(list[0]["Size"], 9);

    let response = send(
        &fixture,
        "GET",
        "/System/Logs/Log?name=LOG_20261119.LOG",
        Some("admin"),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "text/plain; charset=utf-8"
    );
    assert_eq!(text(response).await, "line one\n");

    let missing = send(
        &fixture,
        "GET",
        "/System/Logs/Log?name=nope.log",
        Some("admin"),
    )
    .await;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    assert_eq!(text(missing).await, "\"Log file not found.\"");

    let invalid = send(&fixture, "GET", "/System/Logs/Log?name=%20", Some("admin")).await;
    assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        invalid.headers()[header::CONTENT_TYPE],
        "application/problem+json; charset=utf-8"
    );
    let problem: Value = serde_json::from_str(&text(invalid).await).expect("JSON");
    assert_eq!(problem["title"], "One or more validation errors occurred.");
    assert_eq!(problem["errors"]["name"][0], "The name field is required.");
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn shutdown_and_restart(pool: PgPool) {
    let fixture = fixture(pool).await;
    let denied = send(&fixture, "POST", "/System/Shutdown", Some("user")).await;
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
    // Restart needs an administrator, even from the LAN (M1 review, B).
    let anonymous = send(&fixture, "POST", "/System/Restart", None).await;
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
    let denied = send(&fixture, "POST", "/System/Restart", Some("user")).await;
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
    assert!(!fixture.environment.restart_requested());
    let response = send(&fixture, "POST", "/System/Restart", Some("admin")).await;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert!(fixture.environment.restart_requested());
    assert!(
        !fixture.environment.shutdown.is_cancelled(),
        "after 100 ms, not before"
    );
    tokio::time::timeout(
        Duration::from_secs(2),
        fixture.environment.shutdown.cancelled(),
    )
    .await
    .expect("the server stops");
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn old_logs_are_archived_and_still_served(pool: PgPool) {
    let fixture = fixture(pool).await;
    let log_dir = fixture.dirs.path().join("log");
    let old = log_dir.join("log.2026-11-01.log");
    fs::write(&old, "an old line\n").expect("log");
    let file = fs::File::options().write(true).open(&old).expect("open");
    file.set_modified(std::time::SystemTime::now() - Duration::from_secs(10 * 24 * 3600))
        .expect("aged");
    drop(file);
    let id =
        jf_core::md5_guid("Emby.Server.Implementations.ScheduledTasks.Tasks.DeleteLogFileTask")
            .simple()
            .to_string();
    let run = send(
        &fixture,
        "POST",
        &format!("/ScheduledTasks/Running/{id}"),
        Some("admin"),
    )
    .await;
    assert_eq!(run.status(), StatusCode::NO_CONTENT);
    let mut result = Value::Null;
    for _ in 0..100 {
        let task = send(
            &fixture,
            "GET",
            &format!("/ScheduledTasks/{id}"),
            Some("admin"),
        )
        .await;
        let task: Value = serde_json::from_str(&text(task).await).expect("JSON");
        if task["State"] == "Idle" && task.get("LastExecutionResult").is_some() {
            result = task["LastExecutionResult"].clone();
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(result["Status"], "Completed", "{result}");
    assert!(!old.exists(), "the log left the folder");
    assert!(log_dir.join("archive.log.zst").exists(), "into the archive");
    let response = send(&fixture, "GET", "/System/Logs", Some("admin")).await;
    let list: Value = serde_json::from_str(&text(response).await).expect("JSON");
    let listed = list
        .as_array()
        .expect("logs")
        .iter()
        .find(|log| log["Name"] == "log.2026-11-01.log")
        .expect("still listed")
        .clone();
    assert_eq!(listed["Size"], 12, "its original size");
    let response = send(
        &fixture,
        "GET",
        "/System/Logs/Log?name=log.2026-11-01.log",
        Some("admin"),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CONTENT_LENGTH], "12");
    assert_eq!(text(response).await, "an old line\n");
}

/// The API's `/web/ConfigurationPages` wins over the web client's files.
#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn configuration_pages_beside_the_web_client(pool: PgPool) {
    let fixture = fixture(pool).await;
    let response = send(&fixture, "GET", "/web/configurationpages", Some("admin")).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(text(response).await, "[]");
    let page = send(&fixture, "GET", "/web/ConfigurationPage?name=x", None).await;
    assert_eq!(page.status(), StatusCode::NOT_FOUND);
}
