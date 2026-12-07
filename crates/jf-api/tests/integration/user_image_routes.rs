//! User profile images: upload, serve, tag in `UserDto`, delete.

use crate::common;

use std::io::Cursor;

use axum::body::Body;
use axum::http::Method;
use axum::http::Request;
use axum::http::StatusCode;
use base64::Engine;
use image::RgbImage;
use serde_json::Value;
use sqlx::PgPool;
use tower::ServiceExt;

use common::Fixture;

fn png() -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    RgbImage::from_pixel(16, 16, image::Rgb([9, 8, 7]))
        .write_to(&mut bytes, image::ImageFormat::Png)
        .expect("png");
    bytes.into_inner()
}

/// Status, content type and body of a request.
async fn call(
    f: &Fixture,
    method: Method,
    uri: &str,
    token: Option<&str>,
    content_type: Option<&str>,
    body: Vec<u8>,
) -> (StatusCode, String, Vec<u8>) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        builder = builder.header("Authorization", format!("MediaBrowser Token=\"{token}\""));
    }
    if let Some(content_type) = content_type {
        builder = builder.header("Content-Type", content_type);
    }
    let response = f
        .app
        .clone()
        .oneshot(builder.body(Body::from(body)).expect("request"))
        .await
        .expect("response");
    let status = response.status();
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body")
        .to_vec();
    (status, content_type, body)
}

fn base64(bytes: &[u8]) -> Vec<u8> {
    base64::engine::general_purpose::STANDARD
        .encode(bytes)
        .into_bytes()
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn profile_images_round_trip(pool: PgPool) {
    let f = common::fixture(pool).await;
    let admin = f.users[0].simple().to_string();
    let upload = call(
        &f,
        Method::POST,
        "/UserImage",
        Some("admin-token"),
        Some("image/png"),
        base64(&png()),
    )
    .await;
    assert_eq!(upload.0, StatusCode::NO_CONTENT);
    let (_, user) = common::get(&f, "admin-token", &format!("/Users/{admin}")).await;
    let user: Value = serde_json::from_str(&user).expect("JSON");
    assert!(
        user["PrimaryImageTag"]
            .as_str()
            .is_some_and(|tag| tag.len() == 32),
        "{user}"
    );
    let served = call(
        &f,
        Method::GET,
        &format!("/UserImage?userId={admin}"),
        None,
        None,
        Vec::new(),
    )
    .await;
    assert_eq!(served.0, StatusCode::OK);
    assert_eq!(served.1, "image/png");
    assert_eq!(served.2, png());
    let own = call(
        &f,
        Method::GET,
        "/UserImage",
        Some("admin-token"),
        None,
        Vec::new(),
    )
    .await;
    assert_eq!(own.2, png(), "the caller's own image");
    let legacy = call(
        &f,
        Method::GET,
        &format!("/Users/{admin}/Images/Primary/0"),
        None,
        None,
        Vec::new(),
    )
    .await;
    assert_eq!(legacy.2, png());
    let anonymous = call(&f, Method::GET, "/UserImage", None, None, Vec::new()).await;
    assert_eq!(anonymous.0, StatusCode::BAD_REQUEST);
    assert_eq!(
        String::from_utf8_lossy(&anonymous.2),
        "\"UserId is required if unauthenticated\""
    );
    let erin = f.users[1].simple().to_string();
    let none = call(
        &f,
        Method::GET,
        &format!("/UserImage?userId={erin}"),
        None,
        None,
        Vec::new(),
    )
    .await;
    assert_eq!(none.0, StatusCode::NOT_FOUND, "Erin has no image");

    let deleted = call(
        &f,
        Method::DELETE,
        "/UserImage",
        Some("admin-token"),
        None,
        Vec::new(),
    )
    .await;
    assert_eq!(deleted.0, StatusCode::NO_CONTENT);
    let gone = call(
        &f,
        Method::GET,
        &format!("/UserImage?userId={admin}"),
        None,
        None,
        Vec::new(),
    )
    .await;
    assert_eq!(gone.0, StatusCode::NOT_FOUND);
    let (_, user) = common::get(&f, "admin-token", &format!("/Users/{admin}")).await;
    let user: Value = serde_json::from_str(&user).expect("JSON");
    assert!(user.get("PrimaryImageTag").is_none(), "{user}");
    let again = call(
        &f,
        Method::DELETE,
        "/UserImage",
        Some("admin-token"),
        None,
        Vec::new(),
    )
    .await;
    assert_eq!(again.0, StatusCode::NO_CONTENT, "nothing to delete");
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn uploads_are_checked(pool: PgPool) {
    let f = common::fixture(pool.clone()).await;
    let admin = f.users[0].simple().to_string();
    let wrong_type = call(
        &f,
        Method::POST,
        "/UserImage",
        Some("admin-token"),
        Some("application/octet-stream"),
        base64(&png()),
    )
    .await;
    assert_eq!(wrong_type.0, StatusCode::BAD_REQUEST);
    assert_eq!(
        String::from_utf8_lossy(&wrong_type.2),
        "\"Incorrect ContentType.\""
    );
    let other_user = call(
        &f,
        Method::POST,
        &format!("/UserImage?userId={admin}"),
        Some("erin-token"),
        Some("image/png"),
        base64(&png()),
    )
    .await;
    assert_eq!(other_user.0, StatusCode::FORBIDDEN, "not an administrator");
    let anonymous = call(
        &f,
        Method::POST,
        "/UserImage",
        None,
        Some("image/png"),
        base64(&png()),
    )
    .await;
    assert_eq!(anonymous.0, StatusCode::UNAUTHORIZED);
    let for_erin = call(
        &f,
        Method::POST,
        &format!("/Users/{}/Images/Primary", f.users[1].simple()),
        Some("admin-token"),
        Some("image/png"),
        base64(&png()),
    )
    .await;
    assert_eq!(for_erin.0, StatusCode::NO_CONTENT, "administrators may");
    sqlx::query("UPDATE users SET enable_user_preference_access = false")
        .execute(&pool)
        .await
        .expect("restricts");
    let restricted = call(
        &f,
        Method::POST,
        "/UserImage",
        Some("erin-token"),
        Some("image/png"),
        base64(&png()),
    )
    .await;
    assert_eq!(restricted.0, StatusCode::FORBIDDEN);
    assert_eq!(
        String::from_utf8_lossy(&restricted.2),
        "\"User is not allowed to update the image.\""
    );
}
