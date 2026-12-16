//! Fallback fonts and the remote subtitle routes (no provider installed).

use crate::common;

use axum::http::StatusCode;
use serde_json::Value;
use sqlx::PgPool;

#[foxden_test_database::test]
async fn fallback_fonts(pool: PgPool) {
    let f = common::fixture(pool).await;
    let (status, body) = common::get(&f, "admin-token", "/FallbackFont/Fonts").await;
    assert_eq!(
        (status, body.as_str()),
        (StatusCode::OK, "[]"),
        "no folder set"
    );
    let (status, body) = common::get(&f, "admin-token", "/FallbackFont/Fonts/a.ttf").await;
    assert_eq!(
        (status, body.as_str()),
        (StatusCode::OK, ""),
        "an empty 200"
    );

    let fonts = tempfile::tempdir().expect("font folder");
    std::fs::write(fonts.path().join("a.ttf"), [1; 10]).expect("font");
    std::fs::write(fonts.path().join("b.woff2"), [2; 5]).expect("font");
    std::fs::write(fonts.path().join("empty.otf"), []).expect("font");
    std::fs::write(fonts.path().join("notes.txt"), [3; 1]).expect("text");
    let config_dir = f.data_path.parent().expect("config folder");
    std::fs::write(
        config_dir.join("encoding.toml"),
        format!("FallbackFontPath = {:?}\n", fonts.path().to_string_lossy()),
    )
    .expect("encoding options");

    let (status, body) = common::get(&f, "admin-token", "/FallbackFont/Fonts").await;
    assert_eq!(status, StatusCode::OK);
    let list: Value = serde_json::from_str(&body).expect("JSON");
    let names: Vec<(&str, i64)> = list
        .as_array()
        .expect("array")
        .iter()
        .map(|font| {
            (
                font["Name"].as_str().expect("name"),
                font["Size"].as_i64().expect("size"),
            )
        })
        .collect();
    assert_eq!(
        names,
        [("empty.otf", 0), ("b.woff2", 5), ("a.ttf", 10)],
        "fonts by size"
    );
    assert!(list[0]["DateModified"].is_string(), "{body}");

    let (status, body) = common::get(&f, "admin-token", "/FallbackFont/Fonts/A.TTF").await;
    assert_eq!(
        (status, body.len()),
        (StatusCode::OK, 10),
        "by name, ignoring case"
    );
    let (status, body) = common::get(&f, "admin-token", "/FallbackFont/Fonts/empty.otf").await;
    assert_eq!(
        (status, body.as_str()),
        (StatusCode::OK, ""),
        "an empty font"
    );
    let (status, _) = common::get(&f, "admin-token", "/FallbackFont/Fonts/missing.ttf").await;
    assert_eq!(
        status,
        StatusCode::INTERNAL_SERVER_ERROR,
        "Jellyfin's First fails"
    );
}

#[foxden_test_database::test]
async fn remote_subtitles_without_providers(pool: PgPool) {
    let f = common::fixture(pool).await;
    let heat = f.heat.id.as_uuid();
    let (status, body) = common::get(
        &f,
        "key-token",
        &format!("/Items/{heat}/RemoteSearch/Subtitles/eng"),
    )
    .await;
    assert_eq!((status, body.as_str()), (StatusCode::OK, "[]"));
    let other = uuid::Uuid::from_u128(0x5eed);
    let (status, _) = common::get(
        &f,
        "key-token",
        &format!("/Items/{other}/RemoteSearch/Subtitles/eng"),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = common::send(
        &f,
        axum::http::Method::POST,
        "key-token",
        &format!("/Items/{heat}/RemoteSearch/Subtitles/abc_123"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "the failure is logged");
    let (status, _) = common::get(&f, "key-token", "/Providers/Subtitles/Subtitles/abc_123").await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    let (status, _) =
        common::get(&f, "admin-token", "/Providers/Subtitles/Subtitles/abc_123").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "without subtitle management");
}
