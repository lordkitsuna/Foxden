//! The web client's subtitle editor (`/web/item/{id}/subtitles`,
//! P23.5c): uploading and deleting a video's subtitle files.

use std::path::PathBuf;

use axum::body::Body;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::Response;
use foxden_core::FileData;
use serde_json::Value;
use sqlx::PgPool;
use tempfile::TempDir;
use tower::ServiceExt;

use crate::metadata_editor_pages;
use crate::web_pages;
use crate::web_pages::Fixture;

const BOUNDARY: &str = "foxden-test-boundary";

const SRT: &str = "1\r\n00:00:01,000 --> 00:00:02,000\r\nHello.\r\n";

/// Posts the upload form: `language`, forced, and a file named `file_name`.
async fn upload(f: &Fixture, cookie: &str, uri: &str, language: &str, file_name: &str) -> Response {
    let body = format!(
        "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{file_name}\"\r\n\
         Content-Type: application/octet-stream\r\n\r\n{SRT}\r\n\
         --{BOUNDARY}\r\nContent-Disposition: form-data; name=\"language\"\r\n\r\n{language}\r\n\
         --{BOUNDARY}\r\nContent-Disposition: form-data; name=\"forced\"\r\n\r\ntrue\r\n\
         --{BOUNDARY}--\r\n"
    );
    let request = Request::post(uri)
        .header("sec-fetch-site", "same-origin")
        .header(header::COOKIE, cookie)
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={BOUNDARY}"),
        )
        .body(Body::from(body))
        .expect("request");
    f.app.clone().oneshot(request).await.expect("infallible")
}

/// Lets erin upload subtitles (`EnableSubtitleManagement`).
async fn manage_subtitles(pool: &PgPool) {
    sqlx::query("UPDATE users SET enable_subtitle_management = true WHERE username = 'erin'")
        .execute(pool)
        .await
        .expect("permission");
}

/// Points Heat at a real video in a folder of its own (the upload
/// re-reads the video's streams).
async fn real_video(f: &Fixture, pool: &PgPool) -> TempDir {
    // The fixture's credits name person ids of another data folder than
    // the server's, which the refresh's save cannot keep
    // (docs/pitfalls.md).
    sqlx::query("DELETE FROM people")
        .execute(pool)
        .await
        .expect("no credits");
    let folder = tempfile::tempdir().expect("media folder");
    let video = folder.path().join("Heat.mkv");
    let source =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/media/h264_aac_subs.mkv");
    std::fs::copy(source, &video).expect("video");
    let items = f.database.items();
    let mut heat = items.get(f.heat).await.expect("read").expect("heat");
    heat.path = Some(video.to_string_lossy().into_owned());
    heat.file = Some(FileData::default());
    items.save(&heat).await.expect("heat");
    folder
}

/// The video's external subtitle streams.
async fn subtitles(f: &Fixture, cookie: &str, id: &str) -> Vec<Value> {
    let item = web_pages::api_json(f, cookie, &format!("/Items/{id}")).await;
    item["MediaStreams"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|stream| stream["Type"] == "Subtitle" && stream["IsExternal"] == true)
        .cloned()
        .collect()
}

#[foxden_test_database::test]
async fn subtitles_are_uploaded_and_deleted(pool: PgPool) {
    let f = web_pages::fixture(pool.clone()).await;
    let cookie = metadata_editor_pages::signed_in(&f, &pool, true).await;
    manage_subtitles(&pool).await;
    let _video = real_video(&f, &pool).await;
    let id = f.heat.as_uuid().simple().to_string();
    let uri = format!("/web/item/{id}/subtitles");
    let editor = web_pages::page_text(&f, &cookie, &format!("/web/item/{id}/edit")).await;
    assert!(
        editor.contains(&format!("web/item/{id}/subtitles")),
        "a link"
    );
    let page = web_pages::page_text(&f, &cookie, &uri).await;
    assert!(page.contains("value=\"eng\""), "languages offered");

    let uploaded = upload(&f, &cookie, &uri, "eng", "Heat.srt").await;
    assert_eq!(web_pages::location(&uploaded), uri);
    let tracks = subtitles(&f, &cookie, &id).await;
    assert_eq!(tracks.len(), 1, "{tracks:?}");
    assert_eq!(tracks[0]["IsForced"], true);
    assert_eq!(tracks[0]["Language"], "eng");
    let page = web_pages::page_text(&f, &cookie, &uri).await;
    assert!(page.contains("subtitles/delete"), "{page}");

    let index = tracks[0]["Index"].as_i64().expect("an index");
    let deleted = web_pages::send(
        &f,
        "POST",
        &format!("{uri}/delete"),
        Some(&cookie),
        Some(&format!("index={index}")),
    )
    .await;
    assert_eq!(web_pages::location(&deleted), uri);
    assert!(subtitles(&f, &cookie, &id).await.is_empty());

    let refused = upload(&f, &cookie, &uri, "eng", "notes.txt").await;
    assert_eq!(web_pages::location(&refused), format!("{uri}?failed=1"));
    let no_language = upload(&f, &cookie, &uri, "", "Heat.srt").await;
    assert_eq!(web_pages::location(&no_language), format!("{uri}?failed=1"));
}

#[foxden_test_database::test]
async fn subtitle_managers_upload_but_do_not_delete(pool: PgPool) {
    let f = web_pages::fixture(pool.clone()).await;
    let cookie = metadata_editor_pages::signed_in(&f, &pool, false).await;
    manage_subtitles(&pool).await;
    let id = f.heat.as_uuid().simple().to_string();
    let uri = format!("/web/item/{id}/subtitles");
    let uploaded = upload(&f, &cookie, &uri, "eng", "Heat.srt").await;
    assert_eq!(web_pages::location(&uploaded), uri);
    let page = web_pages::page_text(&f, &cookie, &uri).await;
    assert!(page.contains("multipart/form-data"), "an upload form");
    assert!(
        !page.contains("subtitles/delete"),
        "deleting needs an administrator"
    );
}

#[foxden_test_database::test]
async fn administrators_without_the_permission_only_delete(pool: PgPool) {
    let f = web_pages::fixture(pool.clone()).await;
    let cookie = metadata_editor_pages::signed_in(&f, &pool, true).await;
    let id = f.heat.as_uuid().simple().to_string();
    let page = web_pages::page_text(&f, &cookie, &format!("/web/item/{id}/subtitles")).await;
    assert!(!page.contains("multipart/form-data"), "no upload form");
}

#[foxden_test_database::test]
async fn other_users_may_not_change_subtitles(pool: PgPool) {
    let f = web_pages::fixture(pool.clone()).await;
    let cookie = metadata_editor_pages::signed_in(&f, &pool, false).await;
    let id = f.heat.as_uuid().simple().to_string();
    let uri = format!("/web/item/{id}/subtitles");
    let page = web_pages::send(&f, "GET", &uri, Some(&cookie), None).await;
    assert_eq!(page.status(), StatusCode::FORBIDDEN);
    let uploaded = upload(&f, &cookie, &uri, "eng", "Heat.srt").await;
    assert_eq!(uploaded.status(), StatusCode::FORBIDDEN);
    assert!(subtitles(&f, &cookie, &id).await.is_empty());
}
