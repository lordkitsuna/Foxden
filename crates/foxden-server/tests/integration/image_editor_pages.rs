//! The web client's image editor (`/web/item/{id}/images`, P23.5b):
//! uploading, ordering and deleting an item's images.

use std::io::Cursor;

use axum::body::Body;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::Response;
use serde_json::Value;
use sqlx::PgPool;
use tower::ServiceExt;

use crate::metadata_editor_pages;
use crate::web_pages;
use crate::web_pages::Fixture;

const BOUNDARY: &str = "foxden-test-boundary";

/// A 16x16 PNG of one colour.
pub(crate) fn png(red: u8) -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    image::RgbImage::from_pixel(16, 16, image::Rgb([red, 8, 7]))
        .write_to(&mut bytes, image::ImageFormat::Png)
        .expect("png");
    bytes.into_inner()
}

/// Posts the upload form: `kind` and a file of `content_type`.
pub(crate) async fn upload(
    f: &Fixture,
    cookie: &str,
    uri: &str,
    kind: &str,
    content_type: &str,
    file: &[u8],
) -> Response {
    let mut body = format!(
        "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"type\"\r\n\r\n{kind}\r\n\
         --{BOUNDARY}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"picture\"\r\n\
         Content-Type: {content_type}\r\n\r\n"
    )
    .into_bytes();
    body.extend_from_slice(file);
    body.extend_from_slice(format!("\r\n--{BOUNDARY}--\r\n").as_bytes());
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

/// The item's images of `kind`, by index.
async fn images(f: &Fixture, cookie: &str, id: &str, kind: &str) -> Vec<Value> {
    let infos = web_pages::api_json(f, cookie, &format!("/Items/{id}/Images")).await;
    let mut found: Vec<Value> = infos
        .as_array()
        .into_iter()
        .flatten()
        .filter(|info| info["ImageType"] == kind)
        .cloned()
        .collect();
    found.sort_by_key(|info| info["ImageIndex"].as_i64());
    found
}

#[foxden_test_database::test]
async fn images_are_uploaded_ordered_and_deleted(pool: PgPool) {
    let f = web_pages::fixture(pool.clone()).await;
    let cookie = metadata_editor_pages::signed_in(&f, &pool, true).await;
    let id = f.heat.as_uuid().simple().to_string();
    let uri = format!("/web/item/{id}/images");
    let editor = web_pages::page_text(&f, &cookie, &format!("/web/item/{id}/edit")).await;
    assert!(editor.contains(&format!("web/item/{id}/images")), "a link");

    let uploaded = upload(&f, &cookie, &uri, "Primary", "image/png", &png(1)).await;
    assert_eq!(uploaded.status(), StatusCode::SEE_OTHER);
    assert_eq!(web_pages::location(&uploaded), uri, "{uri}");
    assert_eq!(images(&f, &cookie, &id, "Primary").await.len(), 1);
    for red in [2, 3] {
        upload(&f, &cookie, &uri, "Backdrop", "image/png", &png(red)).await;
    }
    let backdrops = images(&f, &cookie, &id, "Backdrop").await;
    assert_eq!(backdrops.len(), 2);
    let first = backdrops[0]["Path"].clone();
    let page = web_pages::page_text(&f, &cookie, &uri).await;
    assert!(page.contains("images/move"), "backdrops move");
    assert!(page.contains("name=\"type\" value=\"Primary\""), "{page}");

    let moved = web_pages::send(
        &f,
        "POST",
        &format!("{uri}/move"),
        Some(&cookie),
        Some("index=0&to=1"),
    )
    .await;
    assert_eq!(web_pages::location(&moved), uri);
    let backdrops = images(&f, &cookie, &id, "Backdrop").await;
    assert_eq!(backdrops[1]["Path"], first, "the first is second now");

    let deleted = web_pages::send(
        &f,
        "POST",
        &format!("{uri}/delete"),
        Some(&cookie),
        Some("type=Primary&index="),
    )
    .await;
    assert_eq!(web_pages::location(&deleted), uri);
    assert!(images(&f, &cookie, &id, "Primary").await.is_empty());

    let refused = upload(&f, &cookie, &uri, "Primary", "text/plain", b"not a picture").await;
    assert_eq!(web_pages::location(&refused), format!("{uri}?failed=1"));
}

#[foxden_test_database::test]
async fn other_users_may_not_change_images(pool: PgPool) {
    let f = web_pages::fixture(pool.clone()).await;
    let cookie = metadata_editor_pages::signed_in(&f, &pool, false).await;
    let id = f.heat.as_uuid().simple().to_string();
    let uri = format!("/web/item/{id}/images");
    let page = web_pages::send(&f, "GET", &uri, Some(&cookie), None).await;
    assert_eq!(page.status(), StatusCode::FORBIDDEN);
    let uploaded = upload(&f, &cookie, &uri, "Primary", "image/png", &png(1)).await;
    assert_eq!(uploaded.status(), StatusCode::FORBIDDEN);
    assert!(images(&f, &cookie, &id, "Primary").await.is_empty());
}
