//! The Devices and Auth key routes through the full HTTP shell.

use std::sync::Arc;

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
use serde_json::json;
use sqlx::PgPool;
use tempfile::TempDir;
use tower::ServiceExt;
use uuid::Uuid;

struct Fixture {
    app: Router,
    pool: PgPool,
    erin: Uuid,
    _dirs: TempDir,
}

async fn add_user(pool: &PgPool, database: &Database, name: &str, admin: bool) -> Uuid {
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
    id
}

async fn fixture(pool: PgPool) -> Fixture {
    let dirs = tempfile::tempdir().expect("temp dir");
    let config = Arc::new(ConfigStore::open(dirs.path()).expect("config"));
    let mut server = (*config.server()).clone();
    server.is_startup_wizard_completed = true;
    config.save_server(server).expect("save");
    let database = Database::from_pool(pool.clone()).await.expect("database");
    add_user(&pool, &database, "admin", true).await;
    let erin = add_user(&pool, &database, "erin", false).await;
    let state = AppState::new(
        config,
        database,
        Arc::new(ServerIdentity::with_id(
            "0123456789abcdef0123456789abcdef".to_owned(),
        )),
        Arc::new(ServerEnvironment::for_dir(dirs.path())),
    );
    Fixture {
        app: jf_server::app(
            state,
            &jf_server::WebFolders::below(&dirs.path().join("web")),
        ),
        pool,
        erin,
        _dirs: dirs,
    }
}

async fn send(
    fixture: &Fixture,
    method: &str,
    uri: &str,
    token: &str,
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

async fn json(response: Response) -> Value {
    assert_eq!(response.status(), StatusCode::OK, "expected a JSON result");
    let bytes = body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    serde_json::from_slice(&bytes).expect("JSON")
}

/// Logs erin in from "laptop-1" through the API, so a session exists.
async fn login_erin(fixture: &Fixture) -> String {
    let request = Request::post("/Users/AuthenticateByName")
        .header(
            header::AUTHORIZATION,
            "MediaBrowser Client=\"Web\", Device=\"Firefox\", DeviceId=\"laptop-1\", Version=\"2\"",
        )
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(r#"{"Username":"erin","Pw":""}"#))
        .expect("request");
    let result = json(
        fixture
            .app
            .clone()
            .oneshot(request)
            .await
            .expect("infallible"),
    )
    .await;
    result["AccessToken"].as_str().expect("token").to_owned()
}

fn device_ids(result: &Value) -> Vec<&str> {
    result["Items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|device| device["Id"].as_str().expect("id"))
        .collect()
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn listing_and_reading_devices(pool: PgPool) {
    let fixture = fixture(pool).await;
    login_erin(&fixture).await;
    assert_eq!(
        send(&fixture, "GET", "/Devices", "erin-token", None)
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    let all = json(send(&fixture, "GET", "/Devices", "admin-token", None).await).await;
    assert_eq!(all["TotalRecordCount"], 3);
    let mut ids = device_ids(&all);
    ids.sort_unstable();
    assert_eq!(ids, ["admin-dev", "erin-dev", "laptop-1"]);
    let dates: Vec<&str> = all["Items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|device| device["DateLastActivity"].as_str().expect("date"))
        .collect();
    let mut sorted = dates.clone();
    sorted.sort_unstable_by(|left, right| right.cmp(left));
    assert_eq!(dates, sorted, "most recently active first");
    assert_eq!(
        all["Items"][0]["Id"], "laptop-1",
        "the login is the latest activity"
    );

    sqlx::query("UPDATE users SET enable_all_devices = false WHERE id = $1;")
        .bind(fixture.erin)
        .execute(&fixture.pool)
        .await
        .expect("devices");
    sqlx::query("INSERT INTO user_preferences (user_id, kind, values) VALUES ($1, 'EnabledDevices', '{LAPTOP-1}')")
        .bind(fixture.erin)
        .execute(&fixture.pool)
        .await
        .expect("preference");
    let for_erin = json(
        send(
            &fixture,
            "GET",
            &format!("/Devices?userId={}", fixture.erin),
            "admin-token",
            None,
        )
        .await,
    )
    .await;
    assert_eq!(
        device_ids(&for_erin),
        ["laptop-1"],
        "only devices erin may use"
    );
    let unknown = format!("/Devices?userId={}", Uuid::new_v4());
    assert_eq!(
        send(&fixture, "GET", &unknown, "admin-token", None)
            .await
            .status(),
        StatusCode::NOT_FOUND
    );

    let info = json(
        send(
            &fixture,
            "GET",
            "/Devices/Info?id=laptop-1",
            "admin-token",
            None,
        )
        .await,
    )
    .await;
    assert_eq!(info["Name"], "Firefox");
    assert_eq!(info["AppName"], "Web");
    assert_eq!(info["LastUserName"], "erin");
    assert_eq!(info["Capabilities"]["SupportsPersistentIdentifier"], true);
    assert!(info.get("AccessToken").is_none(), "never set");
    assert_eq!(
        send(
            &fixture,
            "GET",
            "/Devices/Info?id=nope",
            "admin-token",
            None
        )
        .await
        .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        send(&fixture, "GET", "/Devices/Info", "admin-token", None)
            .await
            .status(),
        StatusCode::BAD_REQUEST
    );
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn options_and_deleting(pool: PgPool) {
    let fixture = fixture(pool).await;
    let erin = login_erin(&fixture).await;
    let options = "/Devices/Options?id=laptop-1";
    assert_eq!(
        send(&fixture, "GET", options, "admin-token", None)
            .await
            .status(),
        StatusCode::NOT_FOUND
    );
    let named = json!({"CustomName": "Kitchen"});
    assert_eq!(
        send(&fixture, "POST", options, "admin-token", Some(named))
            .await
            .status(),
        StatusCode::NO_CONTENT
    );
    let stored = json(send(&fixture, "GET", options, "admin-token", None).await).await;
    assert_eq!(stored["DeviceId"], "laptop-1");
    assert_eq!(stored["CustomName"], "Kitchen");
    assert!(
        stored["Id"].as_i64().is_some_and(|id| id > 0),
        "an id: {stored}"
    );
    let session = &json(
        send(
            &fixture,
            "GET",
            "/Sessions?deviceId=laptop-1",
            "admin-token",
            None,
        )
        .await,
    )
    .await[0];
    assert_eq!(
        session["DeviceName"], "Kitchen",
        "live sessions take the name"
    );
    assert_eq!(session["HasCustomDeviceName"], true);
    let info = json(
        send(
            &fixture,
            "GET",
            "/Devices/Info?id=laptop-1",
            "admin-token",
            None,
        )
        .await,
    )
    .await;
    assert_eq!(info["CustomName"], "Kitchen");

    assert_eq!(
        send(
            &fixture,
            "POST",
            options,
            "admin-token",
            Some(json!({"CustomName": null}))
        )
        .await
        .status(),
        StatusCode::NO_CONTENT
    );
    let session = &json(
        send(
            &fixture,
            "GET",
            "/Sessions?deviceId=laptop-1",
            "admin-token",
            None,
        )
        .await,
    )
    .await[0];
    assert_eq!(session["HasCustomDeviceName"], false);

    assert_eq!(
        send(
            &fixture,
            "DELETE",
            "/Devices?id=laptop-1",
            "admin-token",
            None
        )
        .await
        .status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        send(&fixture, "GET", "/Users/Me", &erin, None)
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let left = json(
        send(
            &fixture,
            "GET",
            "/Sessions?deviceId=laptop-1",
            "admin-token",
            None,
        )
        .await,
    )
    .await;
    assert_eq!(left, json!([]));
    assert_eq!(
        send(
            &fixture,
            "DELETE",
            "/Devices?id=laptop-1",
            "admin-token",
            None
        )
        .await
        .status(),
        StatusCode::NOT_FOUND
    );
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn api_keys(pool: PgPool) {
    let fixture = fixture(pool).await;
    assert_eq!(
        send(&fixture, "GET", "/Auth/Keys", "erin-token", None)
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    let empty = json(send(&fixture, "GET", "/Auth/Keys", "admin-token", None).await).await;
    assert_eq!(
        empty,
        json!({"Items": [], "TotalRecordCount": 0, "StartIndex": 0})
    );
    assert_eq!(
        send(&fixture, "POST", "/Auth/Keys", "admin-token", None)
            .await
            .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        send(
            &fixture,
            "POST",
            "/Auth/Keys?app=Sonarr",
            "admin-token",
            None
        )
        .await
        .status(),
        StatusCode::NO_CONTENT
    );
    let keys = json(send(&fixture, "GET", "/Auth/Keys", "admin-token", None).await).await;
    let key = &keys["Items"][0];
    assert_eq!(key["AppName"], "Sonarr");
    assert_eq!(key["DeviceId"], "");
    assert_eq!(key["Id"], 0);
    assert_eq!(key["IsActive"], false);
    assert_eq!(key["DateLastActivity"], "0001-01-01T00:00:00.0000000Z");
    let token = key["AccessToken"].as_str().expect("token").to_owned();
    assert_eq!(token.len(), 32);
    assert_eq!(
        send(&fixture, "GET", "/Auth/Keys", &token, None)
            .await
            .status(),
        StatusCode::OK,
        "keys are administrators"
    );

    let revoke = format!("/Auth/Keys/{token}");
    assert_eq!(
        send(&fixture, "DELETE", &revoke, "admin-token", None)
            .await
            .status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        send(&fixture, "GET", "/Auth/Keys", &token, None)
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        send(&fixture, "DELETE", &revoke, "admin-token", None)
            .await
            .status(),
        StatusCode::NO_CONTENT,
        "an unknown key is fine"
    );
}
