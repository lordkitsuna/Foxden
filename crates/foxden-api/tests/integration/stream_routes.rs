//! The static stream routes (`/Videos|Audio/{itemId}/stream[.{container}]`)
//! through the API router, on files in a temporary folder.

use crate::common;

use axum::body;
use axum::body::Body;
use axum::http::HeaderMap;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use foxden_core::FileData;
use foxden_core::Item;
use foxden_core::ItemKind;
use foxden_core::MediaType;
use sqlx::PgPool;
use tempfile::TempDir;
use tower::ServiceExt;

use common::Fixture;

const CONTENT: &[u8] = b"0123456789abcdefghij";

struct Answer {
    status: StatusCode,
    headers: HeaderMap,
    body: Vec<u8>,
}

impl Answer {
    fn header(&self, name: &header::HeaderName) -> Option<&str> {
        self.headers.get(name).and_then(|value| value.to_str().ok())
    }
}

async fn call(
    f: &Fixture,
    method: &str,
    uri: &str,
    token: Option<&str>,
    extra: &[(header::HeaderName, &str)],
) -> Answer {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        builder = builder.header(
            header::AUTHORIZATION,
            format!("MediaBrowser Token=\"{token}\""),
        );
    }
    for (name, value) in extra {
        builder = builder.header(name, *value);
    }
    let request = builder.body(Body::empty()).expect("request");
    let response = f.app.clone().oneshot(request).await.expect("infallible");
    let status = response.status();
    let headers = response.headers().clone();
    let body = body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    Answer {
        status,
        headers,
        body: body.to_vec(),
    }
}

fn admin(f: &Fixture, uri: &str) -> impl Future<Output = Answer> {
    call(f, "GET", uri, Some("admin-token"), &[])
}

/// Heat as a real Matroska file in `folder`.
async fn heat_on_disk(f: &Fixture, folder: &TempDir) -> Item {
    let path = folder.path().join("Heat.mkv");
    std::fs::write(&path, CONTENT).expect("file");
    let mut heat = f.heat.clone();
    heat.path = Some(path.to_string_lossy().into_owned());
    heat.file = Some(FileData {
        container: Some("mkv".to_owned()),
        ..FileData::default()
    });
    f.database.items().save(&heat).await.expect("heat");
    heat
}

#[foxden_test_database::test]
async fn static_video(pool: PgPool) {
    let f = common::fixture(pool).await;
    let folder = tempfile::tempdir().expect("folder");
    let heat = heat_on_disk(&f, &folder).await;
    let uri = format!("/Videos/{}/stream?static=true", heat.id);
    let full = admin(&f, &uri).await;
    assert_eq!(
        (full.status, full.body.as_slice()),
        (StatusCode::OK, CONTENT)
    );
    assert_eq!(full.header(&header::CONTENT_TYPE), Some("video/x-matroska"));
    assert_eq!(full.header(&header::CONTENT_LENGTH), Some("20"));
    assert_eq!(full.header(&header::ACCEPT_RANGES), Some("bytes"));
    let modified = full
        .header(&header::LAST_MODIFIED)
        .expect("Last-Modified")
        .to_owned();
    let part = call(
        &f,
        "GET",
        &uri,
        Some("admin-token"),
        &[(header::RANGE, "bytes=2-5")],
    )
    .await;
    assert_eq!(
        (part.status, part.body.as_slice()),
        (StatusCode::PARTIAL_CONTENT, &CONTENT[2..=5])
    );
    assert_eq!(part.header(&header::CONTENT_RANGE), Some("bytes 2-5/20"));
    let tail = call(
        &f,
        "GET",
        &uri,
        Some("admin-token"),
        &[(header::RANGE, "bytes=-3")],
    )
    .await;
    assert_eq!(tail.body.as_slice(), &CONTENT[17..]);
    let head = call(&f, "HEAD", &uri, Some("admin-token"), &[]).await;
    assert_eq!((head.status, head.body.len()), (StatusCode::OK, 0));
    assert_eq!(head.header(&header::CONTENT_LENGTH), Some("20"));
    let cached = call(
        &f,
        "GET",
        &uri,
        Some("admin-token"),
        &[(header::IF_MODIFIED_SINCE, &modified)],
    )
    .await;
    assert_eq!(
        (cached.status, cached.body.len()),
        (StatusCode::NOT_MODIFIED, 0)
    );
    let by_container = format!("/Videos/{}/stream.mp4?Static=True", heat.id);
    let mp4 = admin(&f, &by_container).await;
    assert_eq!(
        (mp4.status, mp4.header(&header::CONTENT_TYPE)),
        (StatusCode::OK, Some("video/mp4"))
    );
    let source = format!("{uri}&mediaSourceId={}", heat.id.as_uuid().simple());
    assert_eq!(admin(&f, &source).await.status, StatusCode::OK);
    assert_eq!(
        full.header(&header::X_CONTENT_TYPE_OPTIONS),
        Some("nosniff")
    );
    assert_eq!(
        full.header(&header::CONTENT_SECURITY_POLICY),
        Some("sandbox")
    );
    for active in ["html", "svg", "xml", "xhtml"] {
        let page = admin(
            &f,
            &format!("/Videos/{}/stream.{active}?static=true", heat.id),
        )
        .await;
        assert_eq!(
            (page.status, page.header(&header::CONTENT_TYPE)),
            (StatusCode::OK, Some("application/octet-stream")),
            "stream.{active} is no page"
        );
        assert_eq!(
            page.header(&header::CONTENT_SECURITY_POLICY),
            Some("sandbox"),
            "{active}"
        );
    }
    std::fs::remove_file(folder.path().join("Heat.mkv")).expect("removed");
    assert_eq!(
        admin(&f, &uri).await.status,
        StatusCode::NOT_FOUND,
        "the file is gone"
    );
}

#[foxden_test_database::test]
async fn access(pool: PgPool) {
    let f = common::fixture(pool).await;
    let folder = tempfile::tempdir().expect("folder");
    let heat = heat_on_disk(&f, &folder).await;
    let uri = format!("/Videos/{}/stream?static=true", heat.id);
    assert_eq!(
        call(&f, "GET", &uri, None, &[]).await.status,
        StatusCode::UNAUTHORIZED,
        "ADR 0020"
    );
    let keyed = call(&f, "GET", &format!("{uri}&api_key=admin-token"), None, &[]).await;
    assert_eq!(
        (keyed.status, keyed.body.as_slice()),
        (StatusCode::OK, CONTENT),
        "a token in the URL"
    );
    assert_eq!(
        call(&f, "GET", &uri, Some("key-token"), &[]).await.status,
        StatusCode::OK,
        "API keys see all"
    );
    let erin = call(&f, "GET", &uri, Some("erin-token"), &[]).await;
    assert_eq!(erin.status, StatusCode::NOT_FOUND, "not in her libraries");

    // Without media playback, no stream and no playback info (stricter
    // than Jellyfin; audit, 2026-12-22).
    sqlx::query("UPDATE users SET enable_media_playback = false WHERE username = 'admin'")
        .execute(f.database.pool())
        .await
        .expect("policy");
    for uri in [
        uri.clone(),
        format!("/Items/{}/PlaybackInfo", heat.id),
        format!("/Items/{}/File", heat.id),
        format!("/Videos/{}/master.m3u8?mediaSourceId={}", heat.id, heat.id),
    ] {
        assert_eq!(admin(&f, &uri).await.status, StatusCode::FORBIDDEN, "{uri}");
    }
}

#[foxden_test_database::test]
async fn refusals(pool: PgPool) {
    let f = common::fixture(pool).await;
    let folder = tempfile::tempdir().expect("folder");
    let heat = heat_on_disk(&f, &folder).await;
    let base = format!("/Videos/{}/stream", heat.id);
    for (query, status) in [
        ("", StatusCode::INTERNAL_SERVER_ERROR),
        ("?static=false", StatusCode::INTERNAL_SERVER_ERROR),
        ("?params=;;;true", StatusCode::INTERNAL_SERVER_ERROR),
        ("?static=true&mediaSourceId=other", StatusCode::NOT_FOUND),
        ("?static=true&liveStreamId=x", StatusCode::NOT_FOUND),
        ("?static=true&container=a/b", StatusCode::BAD_REQUEST),
        ("?static=maybe", StatusCode::BAD_REQUEST),
    ] {
        assert_eq!(
            admin(&f, &format!("{base}{query}")).await.status,
            status,
            "{query}"
        );
    }
    let unknown = format!("/Videos/{}/stream?static=true", uuid::Uuid::new_v4());
    assert_eq!(admin(&f, &unknown).await.status, StatusCode::NOT_FOUND);
    let folder_stream = format!("/Videos/{}/stream?static=true", f.movies.id);
    assert_eq!(
        admin(&f, &folder_stream).await.status,
        StatusCode::BAD_REQUEST,
        "no source"
    );
    let mut folder_item = heat.clone();
    folder_item.path = Some(folder.path().to_string_lossy().into_owned());
    f.database
        .items()
        .save(&folder_item)
        .await
        .expect("a folder path");
    let answer = admin(&f, &format!("{base}?static=true")).await;
    assert_eq!(answer.status, StatusCode::NOT_FOUND, "not a file");
    let mut remote = heat.clone();
    remote.path = Some("https://media.example/Heat.mkv".to_owned());
    f.database.items().save(&remote).await.expect("remote");
    let answer = admin(&f, &format!("{base}?static=true")).await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    let text = String::from_utf8(answer.body).expect("text");
    assert!(
        text.contains("Input protocol Http cannot be streamed statically"),
        "{text}"
    );
}

#[foxden_test_database::test]
async fn static_audio(pool: PgPool) {
    let f = common::fixture(pool).await;
    let folder = tempfile::tempdir().expect("folder");
    let path = folder.path().join("song.flac");
    std::fs::write(&path, CONTENT).expect("file");
    let path = path.to_string_lossy().into_owned();
    let mut song = common::item(ItemKind::Audio, &path, "Song", Some(&f.movies));
    song.media_type = Some(MediaType::Audio);
    song.is_folder = false;
    song.file = Some(FileData {
        container: Some("flac".to_owned()),
        ..FileData::default()
    });
    common::save_under(&f, &song, &f.movies).await;
    let audio = admin(&f, &format!("/Audio/{}/stream?static=true", song.id)).await;
    assert_eq!(
        (audio.status, audio.header(&header::CONTENT_TYPE)),
        (StatusCode::OK, Some("audio/flac"))
    );
    let legacy = admin(&f, &format!("/Audio/{}/stream?params=;;;true", song.id)).await;
    assert_eq!(
        (legacy.status, legacy.body.as_slice()),
        (StatusCode::OK, CONTENT),
        "Params' static counts for audio"
    );
    let mp3 = admin(&f, &format!("/Audio/{}/stream.mp3?static=true", song.id)).await;
    assert_eq!(
        mp3.header(&header::CONTENT_TYPE),
        Some("audio/mpeg"),
        "the asked container's type"
    );
    let head = call(
        &f,
        "HEAD",
        &format!("/Audio/{}/stream.flac?static=true", song.id),
        Some("admin-token"),
        &[],
    )
    .await;
    assert_eq!((head.status, head.body.len()), (StatusCode::OK, 0));
}
