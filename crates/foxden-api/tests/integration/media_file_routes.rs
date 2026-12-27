//! `/Items/{itemId}/File`, `/Items/{itemId}/Download` and
//! `/Audio/{itemId}/universal` through the API router, on files in a
//! temporary folder.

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
use foxden_core::MediaStream;
use foxden_core::MediaStreamType;
use foxden_core::MediaType;
use foxden_db::ItemMedia;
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
    token: &str,
    extra: &[(header::HeaderName, &str)],
) -> Answer {
    let mut builder = Request::builder().method(method).uri(uri).header(
        header::AUTHORIZATION,
        format!("MediaBrowser Token=\"{token}\""),
    );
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

async fn admin(f: &Fixture, uri: &str) -> Answer {
    call(f, "GET", uri, "admin-token", &[]).await
}

/// Heat as a real Matroska file in `folder`, at `name`.
async fn heat_at(f: &Fixture, folder: &TempDir, name: &str) -> Item {
    let path = folder.path().join(name);
    if !path.exists() {
        std::fs::write(&path, CONTENT).expect("file");
    }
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
async fn original_file(pool: PgPool) {
    let f = common::fixture(pool).await;
    let folder = tempfile::tempdir().expect("folder");
    let heat = heat_at(&f, &folder, "Heat.mkv").await;
    let uri = format!("/Items/{}/File", heat.id);
    let file = admin(&f, &uri).await;
    assert_eq!(
        (file.status, file.body.as_slice()),
        (StatusCode::OK, CONTENT)
    );
    assert_eq!(file.header(&header::CONTENT_TYPE), Some("video/x-matroska"));
    assert_eq!(file.header(&header::CONTENT_DISPOSITION), None);
    let part = call(
        &f,
        "GET",
        &uri,
        "admin-token",
        &[(header::RANGE, "bytes=0-1")],
    )
    .await;
    assert_eq!(
        (part.status, part.body.as_slice()),
        (StatusCode::PARTIAL_CONTENT, &CONTENT[..2])
    );
    assert_eq!(
        call(&f, "GET", &uri, "erin-token", &[]).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(&f, "GET", &uri, "key-token", &[]).await.status,
        StatusCode::OK
    );
    assert_eq!(
        file.header(&header::X_CONTENT_TYPE_OPTIONS),
        Some("nosniff")
    );
    assert_eq!(
        file.header(&header::CONTENT_SECURITY_POLICY),
        Some("sandbox")
    );
    for (name, served) in [
        ("Heat.html", "application/octet-stream"),
        ("Heat.svg", "application/octet-stream"),
        ("Heat.mpp", "application/octet-stream"),
        ("Heat.jpg", "image/jpeg"),
        ("Heat.flac", "audio/flac"),
    ] {
        let named = heat_at(&f, &folder, name).await;
        let answer = admin(&f, &format!("/Items/{}/File", named.id)).await;
        assert_eq!(
            (answer.status, answer.header(&header::CONTENT_TYPE)),
            (StatusCode::OK, Some(served)),
            "{name}"
        );
    }
    heat_at(&f, &folder, "Heat.mkv").await;
    let folder_file = admin(&f, &format!("/Items/{}/File", f.movies.id)).await;
    assert_eq!(
        folder_file.status,
        StatusCode::NOT_FOUND,
        "a folder is no file"
    );
    let mut no_path = heat.clone();
    no_path.path = None;
    f.database.items().save(&no_path).await.expect("saved");
    assert_eq!(
        admin(&f, &uri).await.status,
        StatusCode::BAD_REQUEST,
        "no path"
    );
}

#[foxden_test_database::test]
async fn downloads(pool: PgPool) {
    let f = common::fixture(pool).await;
    let folder = tempfile::tempdir().expect("folder");
    std::fs::write(folder.path().join("Heat.mkv"), CONTENT).expect("file");
    std::os::unix::fs::symlink(
        folder.path().join("Heat.mkv"),
        folder.path().join("Heat \"1995\".mp4"),
    )
    .expect("link");
    let heat = heat_at(&f, &folder, "Heat \"1995\".mp4").await;
    let uri = format!("/Items/{}/Download", heat.id);
    let download = admin(&f, &uri).await;
    assert_eq!(
        (download.status, download.body.as_slice()),
        (StatusCode::OK, CONTENT)
    );
    assert_eq!(
        download.header(&header::CONTENT_DISPOSITION),
        Some("attachment; filename=\"Heat 1995.mp4\"; filename*=UTF-8''Heat%201995.mp4"),
        "quotes dropped from the link's name"
    );
    assert_eq!(
        download.header(&header::CONTENT_TYPE),
        Some("video/x-matroska"),
        "the target's type"
    );
    assert_eq!(
        download.header(&header::X_CONTENT_TYPE_OPTIONS),
        Some("nosniff")
    );
    assert_eq!(
        download.header(&header::CONTENT_SECURITY_POLICY),
        Some("sandbox")
    );
    let logged: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT name, item_id FROM activity_log WHERE type = 'UserDownloadingContent'",
    )
    .fetch_all(f.database.pool())
    .await
    .expect("entries");
    assert_eq!(
        logged,
        [(
            format!("admin is downloading {}", heat.names.name),
            Some(heat.id.as_uuid().simple().to_string())
        )],
        "LogDownloadAsync"
    );
    let file = admin(&f, &format!("/Items/{}/File", heat.id)).await;
    assert_eq!(
        file.header(&header::CONTENT_TYPE),
        Some("video/mp4"),
        "File keeps the link's name"
    );
    let folder_download = admin(&f, &format!("/Items/{}/Download", f.movies.id)).await;
    assert_eq!(
        folder_download.status,
        StatusCode::BAD_REQUEST,
        "not downloadable"
    );
    assert_eq!(
        call(&f, "GET", &uri, "key-token", &[]).await.status,
        StatusCode::OK
    );
    sqlx::query("UPDATE users SET enable_content_downloading = false WHERE username = 'admin'")
        .execute(f.database.pool())
        .await
        .expect("rights");
    assert_eq!(
        admin(&f, &uri).await.status,
        StatusCode::FORBIDDEN,
        "the Download policy"
    );
}

/// A FLAC song (two channels) under Movies, as a real file.
async fn song(f: &Fixture, folder: &TempDir) -> Item {
    let path = folder.path().join("song.flac");
    std::fs::write(&path, CONTENT).expect("file");
    let mut song = common::item(
        ItemKind::Audio,
        &path.to_string_lossy(),
        "Song",
        Some(&f.movies),
    );
    song.media_type = Some(MediaType::Audio);
    song.is_folder = false;
    song.file = Some(FileData {
        container: Some("flac".to_owned()),
        // Jellyfin assumes 40 Mbps for an unknown bitrate.
        total_bitrate: Some(900_000),
        ..FileData::default()
    });
    common::save_under(f, &song, &f.movies).await;
    let mut track = MediaStream::new(0, MediaStreamType::Audio);
    track.codec = Some("flac".to_owned());
    track.audio.channels = Some(2);
    let media = ItemMedia {
        item: song.id,
        streams: vec![track],
        chapters: Vec::new(),
        attachments: Vec::new(),
    };
    f.database
        .items()
        .save_media(&[&media])
        .await
        .expect("media");
    song
}

#[foxden_test_database::test]
async fn universal_audio(pool: PgPool) {
    let f = common::fixture(pool).await;
    let folder = tempfile::tempdir().expect("folder");
    let song = song(&f, &folder).await;
    let base = format!("/Audio/{}/universal", song.id);
    let played = admin(&f, &format!("{base}?container=opus,flac,mp3")).await;
    assert_eq!(
        (played.status, played.body.as_slice()),
        (StatusCode::OK, CONTENT)
    );
    assert_eq!(played.header(&header::CONTENT_TYPE), Some("audio/flac"));
    for (query, status) in [
        ("?container=flac|flac", StatusCode::OK),
        ("?container=flac|aac|mp3", StatusCode::INTERNAL_SERVER_ERROR),
        ("?container=mp3", StatusCode::INTERNAL_SERVER_ERROR),
        ("", StatusCode::INTERNAL_SERVER_ERROR),
        (
            "?container=flac&maxAudioChannels=1",
            StatusCode::INTERNAL_SERVER_ERROR,
        ),
        ("?container=flac&maxAudioChannels=2", StatusCode::OK),
        ("?container=flac&maxAudioSampleRate=8000", StatusCode::OK),
        (
            "?container=flac&maxStreamingBitrate=100000",
            StatusCode::INTERNAL_SERVER_ERROR,
        ),
        (
            "?container=flac&transcodingContainer=a/b",
            StatusCode::BAD_REQUEST,
        ),
        (
            "?container=flac&transcodingProtocol=rtsp",
            StatusCode::BAD_REQUEST,
        ),
        (
            "?container=flac&mediaSourceId=other",
            StatusCode::INTERNAL_SERVER_ERROR,
        ),
    ] {
        assert_eq!(
            admin(&f, &format!("{base}{query}")).await.status,
            status,
            "{query}"
        );
    }
    let uri = format!("{base}?container=flac");
    let part = call(
        &f,
        "GET",
        &uri,
        "admin-token",
        &[(header::RANGE, "bytes=18-")],
    )
    .await;
    assert_eq!(
        (part.status, part.body.as_slice()),
        (StatusCode::PARTIAL_CONTENT, &CONTENT[18..])
    );
    let head = call(&f, "HEAD", &uri, "admin-token", &[]).await;
    assert_eq!((head.status, head.body.len()), (StatusCode::OK, 0));
    assert_eq!(
        call(&f, "GET", &uri, "erin-token", &[]).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(&f, "GET", &uri, "key-token", &[]).await.status,
        StatusCode::NOT_FOUND,
        "no user"
    );
    let as_admin = format!("{uri}&userId={}", f.users[0]);
    assert_eq!(
        call(&f, "GET", &as_admin, "key-token", &[]).await.status,
        StatusCode::OK
    );
    let no_source = admin(
        &f,
        &format!("/Audio/{}/universal?container=flac", f.movies.id),
    )
    .await;
    assert_eq!(
        no_source.status,
        StatusCode::INTERNAL_SERVER_ERROR,
        "Jellyfin indexes the first source"
    );
}
