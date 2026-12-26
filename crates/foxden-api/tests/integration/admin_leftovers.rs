//! Plugin configuration pages (none), client log uploads and the
//! forgot-password PIN.

use crate::common;

use axum::body;
use axum::body::Body;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;
use tower::ServiceExt;

use common::Fixture;

fn json_of(body: &str) -> Value {
    serde_json::from_str(body).expect("JSON")
}

#[foxden_test_database::test]
async fn no_plugin_pages(pool: PgPool) {
    let f = common::fixture(pool).await;
    let (status, body) = common::get(
        &f,
        "admin-token",
        "/web/ConfigurationPages?enableInMainMenu=true",
    )
    .await;
    assert_eq!((status, body.as_str()), (StatusCode::OK, "[]"));
    let (status, _) = common::get(&f, "erin-token", "/web/ConfigurationPages").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let request = Request::get("/web/ConfigurationPage?name=Trakt")
        .body(Body::empty())
        .expect("request");
    let response = f.app.clone().oneshot(request).await.expect("infallible");
    assert_eq!(
        response.status(),
        StatusCode::NOT_FOUND,
        "anonymous, and no page"
    );
}

/// Posts `document` as a client log, with the admin's token and `client`
/// as the client name.
async fn upload(f: &Fixture, client: &str, document: Vec<u8>) -> (StatusCode, String) {
    let request = Request::post("/ClientLog/Document")
        .header(
            header::AUTHORIZATION,
            format!("MediaBrowser Client=\"{client}\", Version=\"10.11\", Token=\"admin-token\""),
        )
        .header(header::CONTENT_TYPE, "text/plain")
        .body(Body::from(document))
        .expect("request");
    let response = f.app.clone().oneshot(request).await.expect("infallible");
    let status = response.status();
    let bytes = body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    (status, String::from_utf8(bytes.to_vec()).expect("UTF-8"))
}

#[foxden_test_database::test]
async fn client_logs_are_stored_in_the_log_folder(pool: PgPool) {
    let f = common::fixture(pool).await;
    let log_dir = f.data_path.parent().expect("program data").join("log");
    std::fs::create_dir_all(&log_dir).expect("log folder");
    let (status, body) = upload(&f, "../../etc/Jellyfin Web", b"line one\n".to_vec()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let name = json_of(&body)["FileName"]
        .as_str()
        .expect("file name")
        .to_owned();
    assert!(
        name.starts_with("upload_Jellyfin Web_10.11_"),
        "the leaf of the client name: {name}"
    );
    assert!(name.ends_with(".log"), "{name}");
    assert_eq!(
        std::fs::read(log_dir.join(&name)).expect("stored"),
        b"line one\n"
    );

    let (status, body) = upload(&f, "Web", vec![b'x'; 1_000_001]).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{body}");
    let mut server = (*f.config.server()).clone();
    server.allow_client_log_upload = false;
    f.config.save_server(server).expect("saves");
    let (status, _) = upload(&f, "Web", b"x".to_vec()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "switched off");
    let stored = std::fs::read_dir(&log_dir).expect("lists").count();
    assert_eq!(stored, 1, "only the first was stored");
}

async fn anonymous_post(f: &Fixture, uri: &str, body: &Value) -> (StatusCode, String) {
    let request = Request::post(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .expect("request");
    let response = f.app.clone().oneshot(request).await.expect("infallible");
    let status = response.status();
    let bytes = body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    (status, String::from_utf8(bytes.to_vec()).expect("UTF-8"))
}

#[foxden_test_database::test]
async fn a_pin_from_the_server_folder_resets_the_password(pool: PgPool) {
    let f = common::fixture(pool).await;
    let program_data = f.data_path.parent().expect("program data").to_path_buf();
    std::fs::create_dir_all(&program_data).expect("folder");
    let (status, body) = anonymous_post(
        &f,
        "/Users/ForgotPassword",
        &json!({"EnteredUsername": "ADMIN"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let result = json_of(&body);
    assert_eq!(result["Action"], "PinCode");
    let pin_file = result["PinFile"].as_str().expect("pin file").to_owned();
    assert!(
        pin_file.starts_with(&program_data.join("passwordreset").display().to_string()),
        "{pin_file}"
    );
    let (_, body) = anonymous_post(
        &f,
        "/Users/ForgotPassword",
        &json!({"EnteredUsername": "nobody"}),
    )
    .await;
    let other = json_of(&body);
    assert_eq!(
        other["Action"], "PinCode",
        "the same answer for an unknown name"
    );
    assert!(
        !std::path::Path::new(other["PinFile"].as_str().expect("path")).exists(),
        "but no file"
    );

    let stored: Value =
        serde_json::from_str(&std::fs::read_to_string(&pin_file).expect("pin file")).expect("JSON");
    let pin = stored["Pin"].as_str().expect("pin").to_owned();
    assert_eq!(
        pin.len(),
        35,
        "16 random bytes, four groups of eight hex digits: {pin}"
    );
    let (status, _) = anonymous_post(
        &f,
        "/Users/ForgotPassword/Pin",
        &json!({"Pin": "00-00-00-00"}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "no reset matches");
    // Dashes and case do not matter.
    let typed = pin.replace('-', "").to_lowercase();
    let (status, body) =
        anonymous_post(&f, "/Users/ForgotPassword/Pin", &json!({"Pin": typed})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        json_of(&body),
        json!({"Success": true, "UsersReset": ["admin"]})
    );
    assert!(
        !std::path::Path::new(&pin_file).exists(),
        "the file is used up"
    );
    let hash = f
        .database
        .users()
        .password_hash(f.users[0])
        .await
        .expect("reads")
        .expect("a password");
    let hash = foxden_auth::PasswordHash::parse(&hash).expect("parses");
    assert!(
        hash.verify(&typed).expect("verifies"),
        "the PIN as entered is the password"
    );
    let (status, _) = common::get(&f, "admin-token", "/Users/Me").await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "the reset signs the user out everywhere"
    );
    let (status, _) = anonymous_post(&f, "/Users/ForgotPassword/Pin", &json!({"Pin": typed})).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "only once");
}

#[foxden_test_database::test]
async fn wrong_pins_are_throttled(pool: PgPool) {
    let f = common::fixture(pool).await;
    let mut statuses = Vec::new();
    for _ in 0..5 {
        let (status, _) = anonymous_post(
            &f,
            "/Users/ForgotPassword/Pin",
            &json!({"Pin": "12-34-56-78"}),
        )
        .await;
        statuses.push(status);
    }
    assert_eq!(
        statuses[..3],
        [StatusCode::NOT_FOUND; 3],
        "three free tries"
    );
    assert!(
        statuses.contains(&StatusCode::TOO_MANY_REQUESTS),
        "{statuses:?}"
    );
}

#[foxden_test_database::test]
async fn an_address_held_back_waits_to_ask_for_a_reset(pool: PgPool) {
    let f = common::fixture(pool).await;
    for _ in 0..3 {
        let (status, _) = anonymous_post(
            &f,
            "/Users/ForgotPassword/Pin",
            &json!({"Pin": "12-34-56-78"}),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "a free try");
    }
    let (status, _) = anonymous_post(
        &f,
        "/Users/ForgotPassword",
        &json!({"EnteredUsername": "admin"}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::TOO_MANY_REQUESTS,
        "the login throttle holds the address back"
    );
}

#[foxden_test_database::test]
async fn an_overlong_name_is_answered_as_an_unknown_one(pool: PgPool) {
    let f = common::fixture(pool).await;
    let program_data = f.data_path.parent().expect("program data").to_path_buf();
    std::fs::create_dir_all(&program_data).expect("folder");
    // A user's name, then more than any name can be.
    let name = format!("admin{}", " ".repeat(foxden_core::MAX_USERNAME_BYTES));
    let (status, body) = anonymous_post(
        &f,
        "/Users/ForgotPassword",
        &json!({"EnteredUsername": name}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let result = json_of(&body);
    assert_eq!(result["Action"], "PinCode");
    let pin_file = result["PinFile"].as_str().expect("pin file");
    assert!(
        !std::path::Path::new(pin_file).exists(),
        "no reset is made: {pin_file}"
    );
    let (status, _) = anonymous_post(
        &f,
        "/Users/ForgotPassword",
        &json!({"EnteredUsername": "admin"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "asking counts as no failure");
}

#[cfg(unix)]
#[foxden_test_database::test]
async fn reset_files_are_the_servers_alone(pool: PgPool) {
    use std::os::unix::fs::PermissionsExt;

    let f = common::fixture(pool).await;
    let program_data = f.data_path.parent().expect("program data").to_path_buf();
    std::fs::create_dir_all(&program_data).expect("folder");
    let (status, body) = anonymous_post(
        &f,
        "/Users/ForgotPassword",
        &json!({"EnteredUsername": "admin"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let pin_file = json_of(&body)["PinFile"]
        .as_str()
        .expect("pin file")
        .to_owned();
    let mode = std::fs::metadata(&pin_file)
        .expect("written")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600, "{mode:o}");
}
