//! The item image routes: the image list, originals, processed images,
//! the legacy path form, headers and access.

use crate::common;

use std::fs::File;
use std::time::Duration;
use std::time::SystemTime;

use axum::body::Body;
use axum::http::HeaderMap;
use axum::http::Method;
use axum::http::Request;
use axum::http::StatusCode;
use chrono::TimeZone;
use chrono::Utc;
use foxden_core::ImageSource;
use foxden_core::ImageType;
use foxden_core::Item;
use foxden_core::ItemImage;
use image::RgbImage;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;
use tempfile::TempDir;
use tower::ServiceExt;

use common::Fixture;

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

#[foxden_test_database::test]
async fn the_image_list(pool: PgPool) {
    let f = common::fixture(pool).await;
    let (heat, dir) = with_artwork(&f).await;
    let (status, body) =
        common::get(&f, "admin-token", &format!("/Items/{}/Images", id(&heat))).await;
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

#[foxden_test_database::test]
async fn originals_are_sent_with_jellyfins_headers(pool: PgPool) {
    let f = common::fixture(pool).await;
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
    assert_eq!(header_text(&answer, "x-content-type-options"), "nosniff");
    assert_eq!(header_text(&answer, "content-security-policy"), "sandbox");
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

/// An image path naming a file that is not an image (an NFO's `<thumb>`
/// pointing at a secret) is never sent.
#[foxden_test_database::test]
async fn files_that_are_not_images_are_not_sent(pool: PgPool) {
    let f = common::fixture(pool).await;
    let dir = tempfile::tempdir().expect("temp dir");
    let secret = dir.path().join("system.toml");
    std::fs::write(&secret, "password = \"hunter2\"").expect("file");
    let mut heat = f.heat.clone();
    heat.images = vec![ItemImage::new(
        ImageType::Primary,
        secret.to_string_lossy().into_owned(),
        None,
    )];
    f.database.items().save(&heat).await.expect("saves");
    let uri = format!("/Items/{}/Images/Primary", id(&heat));
    let answer = request(&f, Method::GET, &uri, &[]).await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND);
    assert!(
        !String::from_utf8_lossy(&answer.body).contains("hunter2"),
        "the file's text"
    );
}

#[foxden_test_database::test]
async fn entity_tags_revalidate_images(pool: PgPool) {
    let f = common::fixture(pool).await;
    let (heat, _dir) = with_artwork(&f).await;
    let uri = format!("/Items/{}/Images/Primary", id(&heat));
    let first = request(&f, Method::GET, &uri, &[]).await;
    let tag = header_text(&first, "etag").to_owned();
    assert!(tag.starts_with("W/\""), "a weak tag: {tag}");

    let strong = tag.trim_start_matches("W/").to_owned();
    let listed = format!("\"a,{tag},b\", \"other\", {tag}");
    for sent in [tag.as_str(), strong.as_str(), "*", listed.as_str()] {
        let again = request(&f, Method::GET, &uri, &[("If-None-Match", sent)]).await;
        assert_eq!(again.status, StatusCode::NOT_MODIFIED, "{sent}");
        assert!(again.body.is_empty(), "{sent}");
        assert_eq!(header_text(&again, "etag"), tag, "{sent}");
        assert_eq!(header_text(&again, "cache-control"), "public", "{sent}");
        assert_eq!(header_text(&again, "vary"), "Accept", "{sent}");
    }
    let quoted_comma = format!("\"x,{tag},y\"");
    let inside = request(&f, Method::GET, &uri, &[("If-None-Match", &quoted_comma)]).await;
    assert_eq!(inside.status, StatusCode::OK, "a comma inside one tag");
    let precedence = request(
        &f,
        Method::GET,
        &format!("{uri}?tag=abc"),
        &[
            ("If-None-Match", "W/\"0\""),
            ("If-Modified-Since", "Mon, 01 Jan 2024 00:00:00 GMT"),
        ],
    )
    .await;
    assert_eq!(
        precedence.status,
        StatusCode::OK,
        "If-None-Match decides over Jellyfin's If-Modified-Since case"
    );
    let stale = request(&f, Method::GET, &uri, &[("If-None-Match", "W/\"0\"")]).await;
    assert_eq!(stale.status, StatusCode::OK);
    assert_eq!(stale.body, first.body);

    let fresh = request(
        &f,
        Method::GET,
        &uri,
        &[
            ("Cache-Control", "no-cache"),
            ("If-None-Match", tag.as_str()),
        ],
    )
    .await;
    assert_eq!(fresh.status, StatusCode::OK, "no-cache asks for the file");
    assert_eq!(header_text(&fresh, "etag"), "", "and gets no tag");

    let webp = request(&f, Method::GET, &format!("{uri}?format=Webp"), &[]).await;
    assert_eq!(header_text(&webp, "content-type"), "image/webp");
    assert_ne!(header_text(&webp, "etag"), tag, "another file, another tag");
    let webp_tag = header_text(&webp, "etag").to_owned();
    let encoded = request(
        &f,
        Method::GET,
        &format!("{uri}?format=Webp"),
        &[("If-None-Match", webp_tag.as_str())],
    )
    .await;
    assert_eq!(encoded.status, StatusCode::NOT_MODIFIED, "an encoded file");
    assert_eq!(
        header_text(&encoded, "last-modified"),
        "Mon, 01 Jan 2024 00:00:00 GMT",
        "dated by the original"
    );
}

/// Dates every file of the processed-image cache `age` back, as if
/// unused since: the next read marks it used (`CacheBudget::read`).
fn age_processed_images(f: &Fixture, age: Duration) -> usize {
    let folder = f
        .state
        .environment
        .paths
        .cache_dir
        .join("images")
        .join("resized-images");
    let mut aged = 0;
    for entry in std::fs::read_dir(&folder).expect("cache folder").flatten() {
        for cached in std::fs::read_dir(entry.path()).expect("folder").flatten() {
            let file = File::options()
                .write(true)
                .open(cached.path())
                .expect("cache file");
            file.set_modified(SystemTime::now() - age).expect("dated");
            aged += 1;
        }
    }
    aged
}

/// A processed image keeps its validators when the cache marks its file
/// used (which moves the file's time): they come from the cache file's
/// name and the original's date.
#[foxden_test_database::test]
async fn processed_validators_survive_cache_use(pool: PgPool) {
    let f = common::fixture(pool).await;
    let (heat, _dir) = with_artwork(&f).await;
    let uri = format!(
        "/Items/{}/Images/Primary?format=Webp&maxWidth=50",
        id(&heat)
    );
    let first = request(&f, Method::GET, &uri, &[]).await;
    assert_eq!(first.status, StatusCode::OK);
    let tag = header_text(&first, "etag").to_owned();
    assert!(tag.starts_with("W/\""), "a weak tag: {tag}");
    let three_days = Duration::from_secs(3 * 24 * 60 * 60);
    assert!(age_processed_images(&f, three_days) > 0, "a cached file");
    let again = request(&f, Method::GET, &uri, &[]).await;
    assert_eq!(again.body, first.body, "the cached file");
    assert_eq!(header_text(&again, "etag"), tag, "the same tag");
    assert_eq!(
        header_text(&again, "last-modified"),
        header_text(&first, "last-modified")
    );
    let revalidated = request(&f, Method::GET, &uri, &[("If-None-Match", tag.as_str())]).await;
    assert_eq!(revalidated.status, StatusCode::NOT_MODIFIED);
}

/// An SVG original may hold scripts: it is never sent as SVG, and every
/// image answer is inert (no sniffing, a sandbox when opened).
#[foxden_test_database::test]
async fn svg_originals_are_sent_inert(pool: PgPool) {
    let f = common::fixture(pool).await;
    let dir = tempfile::tempdir().expect("temp dir");
    let logo = dir.path().join("logo.svg");
    let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\"><script>alert(1)</script></svg>";
    std::fs::write(&logo, svg).expect("file");
    let mut heat = f.heat.clone();
    heat.images = vec![ItemImage::new(
        ImageType::Logo,
        logo.to_string_lossy().into_owned(),
        None,
    )];
    f.database.items().save(&heat).await.expect("saves");
    let uri = format!("/Items/{}/Images/Logo", id(&heat));
    let answer = request(&f, Method::GET, &uri, &[]).await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(answer.body, svg.as_bytes(), "the original's bytes");
    assert_eq!(
        header_text(&answer, "content-type"),
        "application/octet-stream",
        "not an active type"
    );
    assert_eq!(header_text(&answer, "x-content-type-options"), "nosniff");
    assert_eq!(header_text(&answer, "content-security-policy"), "sandbox");
    let resized = request(&f, Method::GET, &format!("{uri}?maxWidth=10"), &[]).await;
    assert_ne!(
        header_text(&resized, "content-type"),
        "image/svg+xml",
        "nor when a size is asked"
    );
}

/// Small files are sent read whole, large ones streamed: the same bytes
/// and length either way.
#[foxden_test_database::test]
async fn small_and_large_files_are_sent_whole(pool: PgPool) {
    let f = common::fixture(pool).await;
    let (mut heat, dir) = with_artwork(&f).await;
    let large = dir.path().join("large.png");
    let mut seed: u32 = 1;
    RgbImage::from_fn(900, 600, |_, _| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let [red, green, blue, _] = seed.to_be_bytes();
        image::Rgb([red, green, blue])
    })
    .save(&large)
    .expect("noise");
    let large_bytes = std::fs::read(&large).expect("file");
    assert!(large_bytes.len() > 1024 * 1024, "{}", large_bytes.len());
    heat.images.push(ItemImage::new(
        ImageType::Thumb,
        large.to_string_lossy().into_owned(),
        None,
    ));
    f.database.items().save(&heat).await.expect("saves");
    let small_bytes = std::fs::read(dir.path().join("fanart.jpg")).expect("file");
    for (kind, bytes) in [("Thumb", &large_bytes), ("Backdrop/0", &small_bytes)] {
        let uri = format!("/Items/{}/Images/{kind}", id(&heat));
        let answer = request(&f, Method::GET, &uri, &[]).await;
        assert_eq!(answer.status, StatusCode::OK, "{kind}");
        assert_eq!(answer.body, *bytes, "{kind}");
        assert_eq!(
            header_text(&answer, "content-length"),
            bytes.len().to_string(),
            "{kind}"
        );
        let stale = request(&f, Method::GET, &uri, &[("If-None-Match", "W/\"0\"")]).await;
        assert_eq!(stale.body, *bytes, "{kind}, asked conditionally");
    }
}

#[foxden_test_database::test]
async fn processed_images(pool: PgPool) {
    let f = common::fixture(pool).await;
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

#[foxden_test_database::test]
async fn missing_and_hidden_images(pool: PgPool) {
    let f = common::fixture(pool).await;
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

/// How often the test server sent its PNG.
static PNG_REQUESTS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Serves a PNG, a 404 and a 500 on a local port; its base URL.
async fn image_server() -> String {
    use axum::routing::get as route_get;
    let png = || async {
        PNG_REQUESTS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let mut bytes = std::io::Cursor::new(Vec::new());
        RgbImage::from_pixel(30, 45, image::Rgb([1, 2, 3]))
            .write_to(&mut bytes, image::ImageFormat::Png)
            .expect("png");
        bytes.into_inner()
    };
    let app = axum::Router::new()
        .route("/poster.png", route_get(png))
        .route("/gone", route_get(|| async { StatusCode::NOT_FOUND }))
        .route(
            "/broken",
            route_get(|| async { StatusCode::INTERNAL_SERVER_ERROR }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("binds");
    let address = listener.local_addr().expect("address");
    tokio::spawn(async move { axum::serve(listener, app).await });
    format!("http://{address}")
}

#[foxden_test_database::test]
async fn nfo_urls_are_fetched_on_first_request(pool: PgPool) {
    let mut f = common::fixture(pool).await;
    // The image server is local: NFO URLs reach public addresses only.
    let cache = f.state.environment.paths.cache_dir.clone();
    let fetcher = foxden_providers::RemoteImageFetcher::reaching_local_addresses(&cache, "test")
        .expect("client");
    f.state.remote_images = std::sync::Arc::new(fetcher);
    f.app = foxden_api::api_router(f.state.clone());
    let base = image_server().await;
    let time = Utc.with_ymd_and_hms(2024, 1, 1, 0, 0, 0).single();
    let nfo = |kind, url: String| ItemImage {
        source: ImageSource::Nfo,
        ..ItemImage::new(kind, url, time)
    };
    let mut heat = f.heat.clone();
    heat.images = vec![
        nfo(ImageType::Primary, format!("{base}/gone|{base}/poster.png")),
        nfo(ImageType::Backdrop, format!("{base}/gone")),
        nfo(ImageType::Logo, format!("{base}/broken")),
    ];
    f.database.items().save(&heat).await.expect("saves");
    let (_, list) = common::get(&f, "admin-token", &format!("/Items/{}/Images", id(&heat))).await;
    let list: Value = serde_json::from_str(&list).expect("JSON");
    let primary_info = |list: &Value| {
        list.as_array()
            .expect("a list")
            .iter()
            .find(|info| info["ImageType"] == "Primary")
            .cloned()
            .expect("the poster")
    };
    assert_eq!(primary_info(&list)["Size"], 0, "not fetched yet");
    let poster = request(
        &f,
        Method::GET,
        &format!("/Items/{}/Images/Primary", id(&heat)),
        &[],
    )
    .await;
    assert_eq!(poster.status, StatusCode::OK);
    assert_eq!(header_text(&poster, "content-type"), "image/png");
    let decoded = image::load_from_memory(&poster.body).expect("decodes");
    assert_eq!((decoded.width(), decoded.height()), (30, 45));
    let stored = f
        .database
        .items()
        .get(heat.id)
        .await
        .expect("reads")
        .expect("stored");
    let primary = stored
        .images
        .iter()
        .find(|image| image.kind == ImageType::Primary)
        .expect("kept");
    assert_eq!((primary.width, primary.height), (30, 45), "facts stored");
    assert!(
        primary
            .blurhash
            .as_deref()
            .is_some_and(|hash| !hash.is_empty())
    );
    assert!(primary.path.starts_with("http://"), "the URL stays");
    let (_, list) = common::get(&f, "admin-token", &format!("/Items/{}/Images", id(&heat))).await;
    let list: Value = serde_json::from_str(&list).expect("JSON");
    assert!(
        primary_info(&list)["Size"]
            .as_i64()
            .is_some_and(|size| size > 0),
        "{list}"
    );
    let gone = request(
        &f,
        Method::GET,
        &format!("/Items/{}/Images/Backdrop", id(&heat)),
        &[],
    )
    .await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
    let stored = f
        .database
        .items()
        .get(heat.id)
        .await
        .expect("reads")
        .expect("stored");
    assert!(
        stored
            .images
            .iter()
            .all(|image| image.kind != ImageType::Backdrop),
        "a gone image is removed"
    );
    let broken = request(
        &f,
        Method::GET,
        &format!("/Items/{}/Images/Logo", id(&heat)),
        &[],
    )
    .await;
    assert_eq!(broken.status, StatusCode::INTERNAL_SERVER_ERROR);
    let again = request(
        &f,
        Method::GET,
        &format!("/Items/{}/Images/Primary?maxWidth=10", id(&heat)),
        &[],
    )
    .await;
    assert_eq!(again.status, StatusCode::OK);
    assert_eq!(
        PNG_REQUESTS.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "served from the cached copy"
    );
}

#[foxden_test_database::test]
async fn by_name_images(pool: PgPool) {
    let f = common::fixture(pool).await;
    let (_, person) = common::get(&f, "admin-token", "/Persons/Al%20Pacino").await;
    let person: Value = serde_json::from_str(&person).expect("JSON");
    let id: foxden_model::JfGuid = person["Id"]
        .as_str()
        .expect("an id")
        .parse()
        .expect("a GUID");
    let dir = tempfile::tempdir().expect("temp dir");
    let photo = dir.path().join("pacino.png");
    RgbImage::new(20, 30).save(&photo).expect("photo");
    let mut item = Item::new(
        foxden_core::ItemId::from_uuid(id.into_uuid()),
        foxden_core::ItemKind::Person,
        "Al Pacino",
    );
    item.images = vec![ItemImage::new(
        ImageType::Primary,
        photo.to_string_lossy().into_owned(),
        None,
    )];
    f.database.items().save(&item).await.expect("saves");
    let found = request(&f, Method::GET, "/Persons/Al%20Pacino/Images/Primary", &[]).await;
    assert_eq!(found.status, StatusCode::OK);
    assert_eq!(found.body, std::fs::read(&photo).expect("file"));
    let indexed = request(
        &f,
        Method::HEAD,
        "/Persons/Al%20Pacino/Images/Primary/0",
        &[],
    )
    .await;
    assert_eq!(indexed.status, StatusCode::OK);
    let genre = request(&f, Method::GET, "/Genres/Drama/Images/Primary", &[]).await;
    assert_eq!(
        genre.status,
        StatusCode::NOT_FOUND,
        "an unsaved genre has no image"
    );
    assert_eq!(
        String::from_utf8_lossy(&genre.body),
        "\"Drama does not have an image of type Primary\""
    );
    let artist = request(&f, Method::GET, "/Artists/Nobody/Images/Primary/0", &[]).await;
    assert_eq!(artist.status, StatusCode::NOT_FOUND);
}

fn base64_png(width: u32, height: u32) -> String {
    use base64::Engine;
    let mut bytes = std::io::Cursor::new(Vec::new());
    RgbImage::from_pixel(width, height, image::Rgb([4, 5, 6]))
        .write_to(&mut bytes, image::ImageFormat::Png)
        .expect("png");
    base64::engine::general_purpose::STANDARD.encode(bytes.into_inner())
}

async fn upload(f: &Fixture, uri: &str, token: &str, body: String) -> StatusCode {
    let authorization = format!("MediaBrowser Token=\"{token}\"");
    let request = Request::builder()
        .method(Method::POST)
        .uri(uri)
        .header("Authorization", authorization)
        .header("Content-Type", "image/png")
        .body(Body::from(body))
        .expect("request");
    f.app
        .clone()
        .oneshot(request)
        .await
        .expect("response")
        .status()
}

#[foxden_test_database::test]
async fn uploads_and_deletes(pool: PgPool) {
    let f = common::fixture(pool).await;
    let (heat, _dir) = with_artwork(&f).await;
    let base = format!("/Items/{}/Images", id(&heat));
    assert_eq!(
        upload(
            &f,
            &format!("{base}/Primary"),
            "admin-token",
            base64_png(10, 20)
        )
        .await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        upload(
            &f,
            &format!("{base}/Primary"),
            "erin-token",
            base64_png(10, 20)
        )
        .await,
        StatusCode::FORBIDDEN,
        "administrators only"
    );
    let stored = f
        .database
        .items()
        .get(heat.id)
        .await
        .expect("reads")
        .expect("stored");
    let primary: Vec<&ItemImage> = stored
        .images
        .iter()
        .filter(|image| image.kind == ImageType::Primary)
        .collect();
    assert_eq!(primary.len(), 1, "the upload replaces the poster");
    assert_eq!(primary[0].source, ImageSource::Uploaded);
    assert_eq!((primary[0].width, primary[0].height), (10, 20));
    let served = request(&f, Method::GET, &format!("{base}/Primary"), &[]).await;
    assert_eq!(
        image::load_from_memory(&served.body)
            .expect("decodes")
            .width(),
        10
    );
    for _ in 0..2 {
        let status = upload(
            &f,
            &format!("{base}/Backdrop/0"),
            "admin-token",
            base64_png(8, 8),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
    }
    let stored = f
        .database
        .items()
        .get(heat.id)
        .await
        .expect("reads")
        .expect("stored");
    let uploaded: Vec<String> = stored
        .images
        .iter()
        .filter(|image| image.source == ImageSource::Uploaded && image.kind == ImageType::Backdrop)
        .map(|image| {
            std::path::Path::new(&image.path)
                .file_name()
                .expect("name")
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert_eq!(uploaded, ["backdrop.png", "backdrop1.png"], "appended");
    assert_eq!(
        stored
            .images
            .iter()
            .filter(|image| image.kind == ImageType::Backdrop)
            .count(),
        4
    );
    let backdrop = stored
        .images
        .iter()
        .find(|image| image.path.ends_with("backdrop.png"))
        .expect("uploaded")
        .path
        .clone();
    let delete = |uri: String| {
        let request = Request::builder()
            .method(Method::DELETE)
            .uri(uri)
            .header("Authorization", "MediaBrowser Token=\"admin-token\"")
            .body(Body::empty())
            .expect("request");
        f.app.clone().oneshot(request)
    };
    let deleted = delete(format!("{base}/Backdrop/2"))
        .await
        .expect("response");
    assert_eq!(deleted.status(), StatusCode::NO_CONTENT);
    assert!(
        !std::path::Path::new(&backdrop).exists(),
        "the file is gone"
    );
    let missing = delete(format!("{base}/Logo")).await.expect("response");
    assert_eq!(
        missing.status(),
        StatusCode::NO_CONTENT,
        "nothing to delete"
    );
    let wrong = delete(format!(
        "/Items/{}/Images/Primary",
        "00000000000000000000000000000abc"
    ))
    .await
    .expect("response");
    assert_eq!(wrong.status(), StatusCode::NOT_FOUND);
    let bad_type = Request::builder()
        .method(Method::POST)
        .uri(format!("{base}/Primary"))
        .header("Authorization", "MediaBrowser Token=\"admin-token\"")
        .header("Content-Type", "text/plain")
        .body(Body::from(base64_png(2, 2)))
        .expect("request");
    let answer = f.app.clone().oneshot(bad_type).await.expect("response");
    assert_eq!(answer.status(), StatusCode::BAD_REQUEST);
}

/// Audit 2026-12-25: an uploaded image is deleted only from the item's
/// metadata folder (its path may come from an import or a restore), and
/// SVG is no upload, whatever type the client declares.
#[foxden_test_database::test]
async fn uploads_are_raster_and_deletes_stay_in_the_metadata_folder(pool: PgPool) {
    use base64::Engine;
    let f = common::fixture(pool).await;
    let (mut heat, dir) = with_artwork(&f).await;
    let base = format!("/Items/{}/Images", id(&heat));
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script></svg>"#;
    let svg = base64::engine::general_purpose::STANDARD.encode(svg);
    assert_eq!(
        upload(&f, &format!("{base}/Logo"), "admin-token", svg).await,
        StatusCode::BAD_REQUEST,
        "SVG bytes declared as PNG"
    );
    let outside = dir.path().join("elsewhere.png");
    RgbImage::new(4, 4).save(&outside).expect("image");
    heat.images.push(ItemImage {
        source: ImageSource::Uploaded,
        ..ItemImage::new(
            ImageType::Logo,
            outside.to_string_lossy().into_owned(),
            None,
        )
    });
    f.database.items().save_images(&heat).await.expect("saves");
    let request = Request::builder()
        .method(Method::DELETE)
        .uri(format!("{base}/Logo"))
        .header("Authorization", "MediaBrowser Token=\"admin-token\"")
        .body(Body::empty())
        .expect("request");
    let deleted = f.app.clone().oneshot(request).await.expect("response");
    assert_eq!(deleted.status(), StatusCode::NO_CONTENT);
    assert!(outside.exists(), "a file outside the metadata folder stays");
    let stored = f
        .database
        .items()
        .get(heat.id)
        .await
        .expect("reads")
        .expect("stored");
    assert!(
        stored
            .images
            .iter()
            .all(|image| image.kind != ImageType::Logo),
        "the image is forgotten"
    );
}

#[foxden_test_database::test]
async fn library_artwork_is_hidden_and_backdrops_reorder(pool: PgPool) {
    let f = common::fixture(pool).await;
    let (heat, dir) = with_artwork(&f).await;
    let base = format!("/Items/{}/Images", id(&heat));
    let call = |method: Method, uri: String| {
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .header("Authorization", "MediaBrowser Token=\"admin-token\"")
            .body(Body::empty())
            .expect("request");
        f.app.clone().oneshot(request)
    };
    let swapped = call(Method::POST, format!("{base}/Backdrop/0/Index?newIndex=1"))
        .await
        .expect("response");
    assert_eq!(swapped.status(), StatusCode::NO_CONTENT);
    let stored = f
        .database
        .items()
        .get(heat.id)
        .await
        .expect("reads")
        .expect("stored");
    let backdrops: Vec<&str> = stored
        .images
        .iter()
        .filter(|image| image.kind == ImageType::Backdrop)
        .map(|image| image.path.rsplit('/').next().expect("name"))
        .collect();
    assert_eq!(backdrops, ["fanart1.jpg", "fanart.jpg"]);
    let singular = call(Method::POST, format!("{base}/Primary/0/Index?newIndex=1"))
        .await
        .expect("response");
    assert_eq!(singular.status(), StatusCode::BAD_REQUEST);
    let missing = call(Method::POST, format!("{base}/Backdrop/0/Index"))
        .await
        .expect("response");
    assert_eq!(
        missing.status(),
        StatusCode::BAD_REQUEST,
        "newIndex is required"
    );

    let deleted = call(Method::DELETE, format!("{base}/Primary"))
        .await
        .expect("response");
    assert_eq!(deleted.status(), StatusCode::NO_CONTENT);
    assert!(dir.path().join("poster.png").exists(), "the file stays");
    let stored = f
        .database
        .items()
        .get(heat.id)
        .await
        .expect("reads")
        .expect("stored");
    assert!(
        stored
            .images
            .iter()
            .all(|image| image.kind != ImageType::Primary)
    );
    assert_eq!(stored.hidden_images.len(), 1);
    assert_eq!(stored.hidden_images[0].kind, ImageType::Primary);
    let gone = request(&f, Method::GET, &format!("{base}/Primary"), &[]).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
}

#[foxden_test_database::test]
async fn the_splashscreen(pool: PgPool) {
    let f = common::fixture(pool).await;
    let admin = [("Authorization", "MediaBrowser Token=\"admin-token\"")];
    let none = request(&f, Method::GET, "/Branding/Splashscreen", &admin).await;
    assert_eq!(
        none.status,
        StatusCode::NOT_FOUND,
        "nothing uploaded or drawn"
    );
    assert_eq!(
        upload(
            &f,
            "/Branding/Splashscreen",
            "admin-token",
            base64_png(30, 10)
        )
        .await,
        StatusCode::NO_CONTENT
    );
    let stored = f.data_path.join("splashscreen-upload.png");
    assert!(
        stored.is_file(),
        "kept in the internal data folder, which backups hold"
    );
    assert_eq!(
        f.config.branding().splashscreen_location.as_deref(),
        Some(&*stored.to_string_lossy())
    );
    assert_eq!(
        upload(
            &f,
            "/Branding/Splashscreen",
            "erin-token",
            base64_png(30, 10)
        )
        .await,
        StatusCode::FORBIDDEN
    );
    let disabled = request(&f, Method::GET, "/Branding/Splashscreen", &[]).await;
    assert_eq!(
        disabled.status,
        StatusCode::NOT_FOUND,
        "disabled for everyone else"
    );
    let shown = request(&f, Method::GET, "/Branding/Splashscreen?tag=x", &admin).await;
    assert_eq!(
        shown.status,
        StatusCode::OK,
        "administrators see it; a tag is no 304"
    );
    assert_eq!(
        image::load_from_memory(&shown.body)
            .expect("decodes")
            .width(),
        30
    );
    assert!(shown.headers.get("transfermode.dlna.org").is_none());
    let mut branding = (*f.config.branding()).clone();
    branding.splashscreen_enabled = true;
    f.config.save_branding(branding).expect("saves");
    let enabled = request(&f, Method::GET, "/Branding/Splashscreen", &[]).await;
    assert_eq!(enabled.status, StatusCode::OK);
    let delete = Request::builder()
        .method(Method::DELETE)
        .uri("/Branding/Splashscreen")
        .header("Authorization", "MediaBrowser Token=\"admin-token\"")
        .body(Body::empty())
        .expect("request");
    let deleted = f.app.clone().oneshot(delete).await.expect("response");
    assert_eq!(deleted.status(), StatusCode::NO_CONTENT);
    let gone = request(&f, Method::GET, "/Branding/Splashscreen", &admin).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
    assert!(f.config.branding().splashscreen_location.is_none());
}
