//! The System routes through the full HTTP shell, and the client address
//! through a real TCP connection.

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body;
use axum::body::Body;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::Response;
use foxden_api::AppState;
use foxden_api::ConfigStore;
use foxden_api::NetworkInterface;
use foxden_api::ServerEnvironment;
use foxden_core::ServerIdentity;
use foxden_db::Database;
use foxden_db::NewDevice;
use hyper::client::conn::http1;
use hyper_util::rt::TokioIo;
use serde_json::Value;
use sqlx::PgPool;
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio::net::TcpStream;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;
use uuid::Uuid;

const SERVER_ID: &str = "0123456789abcdef0123456789abcdef";

struct Fixture {
    app: Router,
    config: Arc<ConfigStore>,
    dirs: TempDir,
}

async fn fixture(pool: PgPool) -> Fixture {
    let dirs = tempfile::tempdir().expect("temp dir");
    let config = Arc::new(ConfigStore::open(dirs.path()).expect("config"));
    let database = Database::from_pool(pool.clone()).await.expect("database");
    let user = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, username, authentication_provider_id, password_reset_provider_id)
         VALUES ($1, 'erin', 'Default', 'Default')",
    )
    .bind(user)
    .execute(&pool)
    .await
    .expect("user");
    database
        .devices()
        .create(&NewDevice {
            user_id: user,
            access_token: "token",
            app_name: "Test",
            app_version: "1",
            device_name: "Bench",
            device_id: "d1",
        })
        .await
        .expect("device");
    let state = AppState::new(
        Arc::clone(&config),
        database,
        Arc::new(ServerIdentity::with_id(SERVER_ID.to_owned())),
        Arc::new(ServerEnvironment::for_dir(dirs.path())),
    );
    Fixture {
        app: foxden_server::app(state, &dirs.path().join("web")),
        config,
        dirs,
    }
}

async fn send(fixture: &Fixture, request: Request<Body>) -> Response {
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

fn get(uri: &str) -> Request<Body> {
    Request::get(uri).body(Body::empty()).expect("request")
}

#[foxden_test_database::test]
async fn public_info_is_anonymous(pool: PgPool) {
    let fixture = fixture(pool).await;
    let response = send(&fixture, get("/System/Info/Public")).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "application/json; charset=utf-8"
    );
    let info: Value = serde_json::from_str(&text(response).await).expect("JSON");
    assert_eq!(info["Id"], SERVER_ID);
    assert_eq!(info["ProductName"], "Jellyfin Server");
    assert_eq!(info["Version"], "10.11.11");
    assert_eq!(info["OperatingSystem"], "");
    assert_eq!(info["StartupWizardCompleted"], false);
    assert!(
        info["ServerName"]
            .as_str()
            .is_some_and(|name| !name.is_empty())
    );
    assert!(
        info["LocalAddress"]
            .as_str()
            .is_some_and(|url| url.starts_with("http://"))
    );
}

#[foxden_test_database::test]
async fn ping_answers_the_product_name(pool: PgPool) {
    let fixture = fixture(pool).await;
    let response = send(&fixture, get("/System/Ping")).await;
    assert_eq!(text(response).await, "\"Jellyfin Server\"");
    let post = Request::post("/System/Ping")
        .body(Body::empty())
        .expect("request");
    assert_eq!(
        text(send(&fixture, post).await).await,
        "\"Jellyfin Server\""
    );
    let plain = Request::get("/System/Ping")
        .header(header::ACCEPT, "text/plain")
        .body(Body::empty())
        .expect("request");
    let response = send(&fixture, plain).await;
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "text/plain; charset=utf-8"
    );
    assert_eq!(text(response).await, "Jellyfin Server");
}

#[foxden_test_database::test]
async fn info_is_open_only_during_the_wizard(pool: PgPool) {
    let fixture = fixture(pool).await;
    let response = send(&fixture, get("/System/Info")).await;
    assert_eq!(response.status(), StatusCode::OK);
    let info: Value = serde_json::from_str(&text(response).await).expect("JSON");
    assert_eq!(info["CanSelfRestart"], true);
    assert_eq!(info["SystemArchitecture"], "X64");
    assert_eq!(info["WebSocketPortNumber"], 8096);
    assert!(
        info["CompletedInstallations"]
            .as_array()
            .is_some_and(Vec::is_empty)
    );
    assert!(info.get("PackageName").is_none(), "null is not written");
    assert!(info["ProgramDataPath"].is_string(), "folders in the wizard");

    let mut server = (*fixture.config.server()).clone();
    server.is_startup_wizard_completed = true;
    fixture.config.save_server(server).expect("save");
    assert_eq!(
        send(&fixture, get("/System/Info")).await.status(),
        StatusCode::UNAUTHORIZED
    );
    let authorized = Request::get("/System/Info")
        .header("Authorization", "MediaBrowser Token=\"token\"")
        .body(Body::empty())
        .expect("request");
    let response = send(&fixture, authorized).await;
    assert_eq!(response.status(), StatusCode::OK);
    let info: Value = serde_json::from_str(&text(response).await).expect("JSON");
    assert!(
        info.get("ProgramDataPath").is_none() && info.get("LogPath").is_none(),
        "no folders for a user who is not an administrator: {info}"
    );
}

#[foxden_test_database::test]
async fn info_names_the_folders_in_use(pool: PgPool) {
    let fixture = fixture(pool).await;
    let transcodes = fixture.dirs.path().join("transcodes-elsewhere");
    std::fs::create_dir(&transcodes).expect("folder");
    std::fs::write(
        fixture.dirs.path().join("encoding.toml"),
        format!(
            "TranscodingTempPath = {:?}\n",
            transcodes.display().to_string()
        ),
    )
    .expect("encoding.toml");
    let mut server = (*fixture.config.server()).clone();
    server.metadata_path = "/nowhere/metadata-setting".to_owned();
    fixture.config.save_server(server).expect("save");
    let response = send(&fixture, get("/System/Info")).await;
    let info: Value = serde_json::from_str(&text(response).await).expect("JSON");
    assert_eq!(
        info["TranscodingTempPath"],
        transcodes.display().to_string(),
        "the transcode folder set"
    );
    let metadata = info["InternalMetadataPath"].as_str().expect("a folder");
    assert!(
        metadata != "/nowhere/metadata-setting" && metadata.ends_with("metadata"),
        "the metadata folder in use, not the unused setting: {metadata}"
    );
    assert_eq!(info["ItemsByNamePath"], metadata);
}

#[foxden_test_database::test]
async fn camel_case_profile(pool: PgPool) {
    let fixture = fixture(pool).await;
    let request = Request::get("/System/Info/Public")
        .header(header::ACCEPT, "application/json; profile=\"CamelCase\"")
        .body(Body::empty())
        .expect("request");
    let response = send(&fixture, request).await;
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "application/json; profile=\"CamelCase\"; charset=utf-8"
    );
    let info: Value = serde_json::from_str(&text(response).await).expect("JSON");
    assert_eq!(info["productName"], "Jellyfin Server");
}

/// Over real TCP from a non-loopback address outside the configured LAN, the
/// endpoint info must see that address (not fall back to loopback).
#[foxden_test_database::test]
async fn endpoint_info_sees_the_tcp_client(pool: PgPool) {
    let Some(address) = NetworkInterface::host_interfaces(true, false)
        .into_iter()
        .map(|interface| interface.address)
        .find(|address: &IpAddr| !address.is_loopback())
    else {
        eprintln!("no non-loopback IPv4 address; skipping");
        return;
    };
    let fixture = fixture(pool).await;
    let mut network = (*fixture.config.network()).clone();
    network.local_network_subnets = vec!["10.254.254.0/24".to_owned()];
    fixture.config.save_network(network).expect("save");

    let listener = TcpListener::bind((address, 0)).await.expect("bind");
    let bound = listener.local_addr().expect("address");
    let shutdown = CancellationToken::new();
    let server = {
        let shutdown = shutdown.clone();
        let app = fixture.app.clone();
        tokio::spawn(async move {
            foxden_server::serve(
                app,
                listener,
                #[cfg(unix)]
                None,
                &shutdown,
                Duration::from_secs(1),
            )
            .await
        })
    };
    let stream = TcpStream::connect(bound).await.expect("connect");
    let (mut sender, connection) = http1::handshake(TokioIo::new(stream))
        .await
        .expect("handshake");
    tokio::spawn(connection);
    let request = Request::get("/System/Endpoint")
        .header(header::HOST, bound.to_string())
        .header("Authorization", "MediaBrowser Token=\"token\"")
        .body(Body::empty())
        .expect("request");
    let response = sender.send_request(request).await.expect("response");
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = body::to_bytes(Body::new(response.into_body()), usize::MAX)
        .await
        .expect("body");
    let info: Value = serde_json::from_slice(&bytes).expect("JSON");
    assert_eq!(
        info["IsInNetwork"], false,
        "{address} is outside the configured LAN"
    );
    assert_eq!(info["IsLocal"], true, "client and server share {address}");
    shutdown.cancel();
    server.await.expect("join").expect("serve");
}
