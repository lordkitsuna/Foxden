//! The web client's lyrics editor (`/web/item/{id}/lyrics`, P23.5d):
//! uploading, showing, searching and deleting a track's lyrics.

use axum::body::Body;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::Response;
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

use crate::metadata_editor_pages;
use crate::web_pages;
use crate::web_pages::Fixture;

const BOUNDARY: &str = "foxden-test-boundary";

const LRC: &str = "[00:01.50]First line\n[01:02.25]Second line\n";

/// Lets erin change lyrics (`EnableLyricManagement`).
async fn manage_lyrics(pool: &PgPool) {
    sqlx::query("UPDATE users SET enable_lyric_management = true WHERE username = 'erin'")
        .execute(pool)
        .await
        .expect("permission");
}

/// The id of the fixture album's first track.
async fn track(f: &Fixture, pool: &PgPool) -> String {
    web_pages::save_album(f).await;
    let id: Uuid = sqlx::query_scalar("SELECT id FROM items WHERE name = 'Polaris'")
        .fetch_one(pool)
        .await
        .expect("track");
    id.simple().to_string()
}

/// Posts the upload form with a file named `file_name`.
async fn upload(f: &Fixture, cookie: &str, uri: &str, file_name: &str) -> Response {
    let body = format!(
        "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{file_name}\"\r\n\
         Content-Type: application/octet-stream\r\n\r\n{LRC}\r\n--{BOUNDARY}--\r\n"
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

#[foxden_test_database::test]
async fn lyrics_are_uploaded_searched_and_deleted(pool: PgPool) {
    let f = web_pages::fixture(pool.clone()).await;
    let cookie = metadata_editor_pages::signed_in(&f, &pool, true).await;
    manage_lyrics(&pool).await;
    let id = track(&f, &pool).await;
    let uri = format!("/web/item/{id}/lyrics");
    let editor = web_pages::page_text(&f, &cookie, &format!("/web/item/{id}/edit")).await;
    assert!(editor.contains(&format!("web/item/{id}/lyrics")), "a link");
    let page = web_pages::page_text(&f, &cookie, &uri).await;
    assert!(!page.contains("lyrics/delete"), "nothing to delete");

    let uploaded = upload(&f, &cookie, &uri, "Polaris.lrc").await;
    assert_eq!(web_pages::location(&uploaded), uri);
    let page = web_pages::page_text(&f, &cookie, &uri).await;
    assert!(page.contains("[00:01.50] First line"), "{page}");
    assert!(page.contains("[01:02.25] Second line"), "{page}");
    assert!(page.contains("lyrics/delete"), "a delete button");

    let searched = web_pages::page_text(&f, &cookie, &format!("{uri}?search=1")).await;
    assert!(
        searched.contains("No lyrics found"),
        "LRCLIB is off for the library: {searched}"
    );
    let refused = web_pages::send(
        &f,
        "POST",
        &format!("{uri}/download"),
        Some(&cookie),
        Some("id=..%2Fx"),
    )
    .await;
    assert_eq!(web_pages::location(&refused), format!("{uri}?failed=1"));

    let deleted = web_pages::send(&f, "POST", &format!("{uri}/delete"), Some(&cookie), None).await;
    assert_eq!(web_pages::location(&deleted), uri);
    let page = web_pages::page_text(&f, &cookie, &uri).await;
    assert!(!page.contains("First line"), "{page}");

    let wrong = upload(&f, &cookie, &uri, "Polaris.doc").await;
    assert_eq!(web_pages::location(&wrong), format!("{uri}?failed=1"));
}

/// The user DTO never says whether one may change lyrics, so the forms
/// show and a refused change says what is missing.
#[foxden_test_database::test]
async fn administrators_without_the_permission_are_told(pool: PgPool) {
    let f = web_pages::fixture(pool.clone()).await;
    let cookie = metadata_editor_pages::signed_in(&f, &pool, true).await;
    let id = track(&f, &pool).await;
    let uri = format!("/web/item/{id}/lyrics");
    let refused = upload(&f, &cookie, &uri, "Polaris.lrc").await;
    assert_eq!(
        web_pages::location(&refused),
        format!("{uri}?failed=forbidden")
    );
    let page = web_pages::page_text(&f, &cookie, &format!("{uri}?failed=forbidden")).await;
    assert!(page.contains("permission to manage lyrics"), "{page}");
    let searched = web_pages::page_text(&f, &cookie, &format!("{uri}?search=1")).await;
    assert!(
        searched.contains("permission to manage lyrics"),
        "{searched}"
    );
}

#[foxden_test_database::test]
async fn other_users_may_not_open_it(pool: PgPool) {
    let f = web_pages::fixture(pool.clone()).await;
    let cookie = metadata_editor_pages::signed_in(&f, &pool, false).await;
    manage_lyrics(&pool).await;
    let id = track(&f, &pool).await;
    let page = web_pages::send(
        &f,
        "GET",
        &format!("/web/item/{id}/lyrics"),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(page.status(), StatusCode::FORBIDDEN);
}
