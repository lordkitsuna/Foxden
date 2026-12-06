//! The item image routes: the image list, originals, processed images,
//! the legacy path form, headers and access.

mod common;

use axum::body::Body;
use axum::http::HeaderMap;
use axum::http::Method;
use axum::http::Request;
use axum::http::StatusCode;
use chrono::TimeZone;
use chrono::Utc;
use image::RgbImage;
use jf_core::ImageType;
use jf_core::Item;
use jf_core::ItemImage;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;
use tempfile::TempDir;
use tower::ServiceExt;

use common::Fixture;
use common::fixture;
use common::get;

/// A response's parts.
struct Answer {
    status: StatusCode,
    headers: HeaderMap,
    body: Vec<u8>,
}

async fn request(f: &Fixture, method: Method, uri: &str, headers: &[(&str, &str)]) -> Answer {
    let mut builder = Request::builder().method(method).uri(uri);
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let response = f
        .app
        .clone()
        .oneshot(builder.body(Body::empty()).expect("request"))
        .await
        .expect("response");
    let status = response.status();
    let headers = response.headers().clone();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body")
        .to_vec();
    Answer {
        status,
        headers,
        body,
    }
}

fn header_text<'a>(answer: &'a Answer, name: &str) -> &'a str {
    answer
        .headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
}

fn id(item: &Item) -> String {
    item.id.as_uuid().simple().to_string()
}

/// Gives Heat a 300 x 450 PNG poster and two backdrops; their folder.
async fn with_artwork(f: &Fixture) -> (Item, TempDir) {
    let dir = tempfile::tempdir().expect("temp dir");
    let poster = dir.path().join("poster.png");
    RgbImage::from_fn(300, 450, |x, y| {
        image::Rgb([
            u8::try_from(x % 256).expect("byte"),
            u8::try_from(y % 256).expect("byte"),
            50,
        ])
    })
    .save(&poster)
    .expect("poster");
    let time = Utc.with_ymd_and_hms(2024, 1, 1, 0, 0, 0).single();
    let mut primary = ItemImage::new(
        ImageType::Primary,
        poster.to_string_lossy().into_owned(),
        time,
    );
    (primary.width, primary.height) = (300, 450);
    primary.blurhash = Some("LKO2?U%2Tw=w".to_owned());
    let mut images = vec![primary];
    for name in ["fanart.jpg", "fanart1.jpg"] {
        let path = dir.path().join(name);
        RgbImage::new(64, 36).save(&path).expect("backdrop");
        images.push(ItemImage::new(
            ImageType::Backdrop,
            path.to_string_lossy().into_owned(),
            time,
        ));
    }
    let mut heat = f.heat.clone();
    heat.images = images;
    f.database.items().save(&heat).await.expect("saves");
    (heat, dir)
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn the_image_list(pool: PgPool) {
    let f = fixture(pool).await;
    let (heat, dir) = with_artwork(&f).await;
    let (status, body) = get(&f, "admin-token", &format!("/Items/{}/Images", id(&heat))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let infos: Value = serde_json::from_str(&body).expect("JSON");
    let poster_size = std::fs::metadata(dir.path().join("poster.png"))
        .expect("file")
        .len();
    assert_eq!(infos[0]["ImageType"], "Primary");
    assert_eq!(infos[0]["ImageIndex"], Value::Null);
    assert_eq!(infos[0]["Size"], json!(poster_size));
    assert_eq!(
        (infos[0]["Width"].clone(), infos[0]["Height"].clone()),
        (json!(300), json!(450))
    );
    assert_eq!(infos[0]["BlurHash"], "LKO2?U%2Tw=w");
    assert_eq!(infos[1]["ImageType"], "Backdrop");
    assert_eq!(infos[1]["ImageIndex"], 0);
    assert_eq!(infos[2]["ImageIndex"], 1);
    assert_eq!(infos[1]["Width"], Value::Null, "size unknown");
    let anonymous = request(
        &f,
        Method::GET,
        &format!("/Items/{}/Images", id(&heat)),
        &[],
    )
    .await;
    assert_eq!(
        anonymous.status,
        StatusCode::UNAUTHORIZED,
        "the list needs a token"
    );
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn originals_are_sent_with_jellyfins_headers(pool: PgPool) {
    let f = fixture(pool).await;
    let (heat, dir) = with_artwork(&f).await;
    let uri = format!("/Items/{}/Images/Primary", id(&heat));
    let answer = request(&f, Method::GET, &uri, &[]).await;
    assert_eq!(answer.status, StatusCode::OK, "no token needed");
    assert_eq!(
        answer.body,
        std::fs::read(dir.path().join("poster.png")).expect("file")
    );
    assert_eq!(header_text(&answer, "content-type"), "image/png");
    assert_eq!(header_text(&answer, "cache-control"), "public");
    assert_eq!(header_text(&answer, "vary"), "Accept");
    assert_eq!(header_text(&answer, "content-disposition"), "attachment");
    assert_eq!(
        header_text(&answer, "last-modified"),
        "Mon, 01 Jan 2024 00:00:00 GMT"
    );
    assert_eq!(header_text(&answer, "transfermode.dlna.org"), "Interactive");
    let tagged = request(&f, Method::GET, &format!("{uri}?tag=abc"), &[]).await;
    assert_eq!(
        header_text(&tagged, "cache-control"),
        "public, max-age=31536000"
    );
    let fresh = request(&f, Method::GET, &uri, &[("Cache-Control", "no-cache")]).await;
    assert_eq!(
        header_text(&fresh, "cache-control"),
        "no-cache, no-store, must-revalidate"
    );
    assert_eq!(
        header_text(&fresh, "pragma"),
        "no-cache, no-store, must-revalidate"
    );
    let head = request(&f, Method::HEAD, &uri, &[]).await;
    assert_eq!(head.status, StatusCode::OK);
    assert!(head.body.is_empty());
    assert_eq!(
        header_text(&head, "content-length"),
        answer.body.len().to_string()
    );
    let old = "Mon, 01 Jan 2024 00:00:00 GMT";
    let not_modified = request(
        &f,
        Method::GET,
        &format!("{uri}?tag=abc"),
        &[("If-Modified-Since", old)],
    )
    .await;
    assert_eq!(
        not_modified.status,
        StatusCode::NOT_MODIFIED,
        "Jellyfin's year-old case"
    );
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn processed_images(pool: PgPool) {
    let f = fixture(pool).await;
    let (heat, _dir) = with_artwork(&f).await;
    let uri = format!("/Items/{}/Images/Primary?maxWidth=100", id(&heat));
    let webp = request(&f, Method::GET, &uri, &[("Accept", "image/webp,*/*")]).await;
    assert_eq!(webp.status, StatusCode::OK);
    assert_eq!(header_text(&webp, "content-type"), "image/webp");
    let decoded = image::load_from_memory(&webp.body).expect("decodes");
    assert_eq!((decoded.width(), decoded.height()), (100, 150));
    let png = request(
        &f,
        Method::GET,
        &format!("{uri}&format=Png"),
        &[("Accept", "image/webp")],
    )
    .await;
    assert_eq!(
        header_text(&png, "content-type"),
        "image/png",
        "format wins"
    );
    let legacy = format!("/Items/{}/Images/Primary/0/abc/Jpg/120/1000/0/0", id(&heat));
    let legacy = request(&f, Method::GET, &legacy, &[]).await;
    assert_eq!(legacy.status, StatusCode::OK);
    assert_eq!(header_text(&legacy, "content-type"), "image/jpeg");
    assert_eq!(
        header_text(&legacy, "cache-control"),
        "public, max-age=31536000"
    );
    let decoded = image::load_from_memory(&legacy.body).expect("decodes");
    assert_eq!(decoded.width(), 120);
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn missing_and_hidden_images(pool: PgPool) {
    let f = fixture(pool).await;
    let (heat, _dir) = with_artwork(&f).await;
    let backdrop = request(
        &f,
        Method::GET,
        &format!("/Items/{}/Images/Backdrop/1", id(&heat)),
        &[],
    )
    .await;
    assert_eq!(backdrop.status, StatusCode::OK);
    let indexed = format!("/Items/{}/Images/Backdrop?imageIndex=1", id(&heat));
    assert_eq!(
        request(&f, Method::GET, &indexed, &[]).await.body,
        backdrop.body
    );
    let beyond = request(
        &f,
        Method::GET,
        &format!("/Items/{}/Images/Backdrop/2", id(&heat)),
        &[],
    )
    .await;
    assert_eq!(beyond.status, StatusCode::NOT_FOUND);
    let logo = request(
        &f,
        Method::GET,
        &format!("/Items/{}/Images/Logo", id(&heat)),
        &[],
    )
    .await;
    assert_eq!(logo.status, StatusCode::NOT_FOUND);
    assert_eq!(
        String::from_utf8_lossy(&logo.body),
        "\"Heat does not have an image of type Logo\"",
        "a JSON string without an Accept header"
    );
    let wrong = request(
        &f,
        Method::GET,
        &format!("/Items/{}/Images/Poster", id(&heat)),
        &[],
    )
    .await;
    assert_eq!(wrong.status, StatusCode::BAD_REQUEST);
    let erin = [("Authorization", "MediaBrowser Token=\"erin-token\"")];
    let hidden = request(
        &f,
        Method::GET,
        &format!("/Items/{}/Images/Primary", id(&heat)),
        &erin,
    )
    .await;
    assert_eq!(hidden.status, StatusCode::NOT_FOUND, "Erin sees only Kids");
    let unknown = request(
        &f,
        Method::GET,
        "/Items/00000000000000000000000000000abc/Images/Primary",
        &[],
    )
    .await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
}
