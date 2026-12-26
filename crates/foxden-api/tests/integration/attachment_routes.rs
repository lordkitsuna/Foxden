//! P15.9g: `GET /Videos/{videoId}/{mediaSourceId}/Attachments/{index}`
//! serves a Matroska file's attached font, extracted on demand (real
//! jellyfin-ffmpeg makes the file; skipped when it is not installed).

use crate::common;

use std::path::Path;
use std::path::PathBuf;
use std::process::Command;

use axum::body;
use axum::body::Body;
use axum::http::Method;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use foxden_core::MediaAttachment;
use foxden_db::ItemMedia;
use sqlx::PgPool;
use tower::ServiceExt;

/// `ass_vtt_subs.mkv` with `fonts` (file names and contents) attached,
/// in `folder`.
fn with_fonts(folder: &Path, fonts: &[(&str, &[u8])]) -> PathBuf {
    let path = folder.join("styled.mkv");
    let ffmpeg = common::real_ffmpeg().expect("ffmpeg").ffmpeg;
    let source =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/media/ass_vtt_subs.mkv");
    let mut command = Command::new(ffmpeg);
    command
        .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
        .arg(source);
    for (name, font) in fonts {
        let font_path = folder.join(name);
        std::fs::write(&font_path, font).expect("font");
        command.arg("-attach").arg(&font_path);
    }
    let status = command
        .args([
            "-metadata:s:t",
            "mimetype=font/ttf",
            "-map",
            "0",
            "-c",
            "copy",
        ])
        .arg(&path)
        .status()
        .expect("ffmpeg runs");
    assert!(status.success(), "the source is made");
    path
}

/// The status, content type and body of an anonymous GET.
async fn fetch(f: &common::Fixture, uri: &str) -> (StatusCode, String, Vec<u8>) {
    let request = Request::builder()
        .method(Method::GET)
        .uri(uri)
        .body(Body::empty())
        .expect("request");
    let response = f.app.clone().oneshot(request).await.expect("infallible");
    let status = response.status();
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let bytes = body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    (status, content_type, bytes.to_vec())
}

#[foxden_test_database::test]
async fn attached_fonts_are_served(pool: PgPool) {
    let Some(f) = common::fixture_with_real_ffmpeg(pool).await else {
        return;
    };
    let temp = tempfile::tempdir().expect("temp dir");
    let font = b"a font, as far as serving goes";
    common::store_as_heat(&f, &with_fonts(temp.path(), &[("font.ttf", font)])).await;
    let media = ItemMedia {
        item: f.heat.id,
        streams: Vec::new(),
        chapters: Vec::new(),
        attachments: vec![
            MediaAttachment {
                index: 3,
                file_name: Some("font.ttf".to_owned()),
                mime_type: Some("font/ttf".to_owned()),
                ..MediaAttachment::default()
            },
            MediaAttachment {
                index: 4,
                codec: Some("mjpeg".to_owned()),
                file_name: Some("cover.jpg".to_owned()),
                ..MediaAttachment::default()
            },
        ],
    };
    f.database
        .items()
        .save_media(&[&media])
        .await
        .expect("media");
    let id = f.heat.id.as_uuid().simple().to_string();
    let base = format!("/Videos/{id}/{id}/Attachments");

    let (status, content_type, body) = fetch(&f, &format!("{base}/3")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(content_type, "font/ttf");
    assert_eq!(body, font, "extracted on demand");
    let (status, _, body) = fetch(&f, &format!("{base}/3")).await;
    assert_eq!(
        (status, body.as_slice()),
        (StatusCode::OK, &font[..]),
        "then from the folder"
    );

    // Sent as a file: its length and time, kept by the client a while,
    // revalidated by its time.
    let request = Request::builder()
        .uri(format!("{base}/3"))
        .body(Body::empty())
        .expect("request");
    let response = f.app.clone().oneshot(request).await.expect("infallible");
    let headers = response.headers().clone();
    assert_eq!(headers[header::CACHE_CONTROL], "private, max-age=86400");
    assert_eq!(headers[header::CONTENT_LENGTH], font.len().to_string());
    assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff", "inert");
    let modified = headers
        .get(header::LAST_MODIFIED)
        .expect("Last-Modified")
        .clone();
    let request = Request::builder()
        .uri(format!("{base}/3"))
        .header(header::IF_MODIFIED_SINCE, modified)
        .body(Body::empty())
        .expect("request");
    let response = f.app.clone().oneshot(request).await.expect("infallible");
    assert_eq!(response.status(), StatusCode::NOT_MODIFIED, "revalidated");

    for (uri, why) in [
        (format!("{base}/4"), "mjpeg is refused"),
        (format!("{base}/9"), "no such attachment"),
        (
            format!(
                "/Videos/{}/{id}/Attachments/3",
                uuid::Uuid::new_v4().simple()
            ),
            "no such video",
        ),
    ] {
        let (status, _, _) = fetch(&f, &uri).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{why}");
    }
}

/// A player asks for all the fonts at once: the requests wait for the
/// extraction already running on the folder instead of racing it (on a
/// slow disk, racing requests answered 404).
#[foxden_test_database::test]
async fn fonts_asked_for_at_once_wait_for_one_extraction(pool: PgPool) {
    let Some(f) = common::fixture_with_real_ffmpeg(pool).await else {
        return;
    };
    let temp = tempfile::tempdir().expect("temp dir");
    let names: Vec<String> = (0..4).map(|n| format!("font{n}.ttf")).collect();
    let contents: Vec<Vec<u8>> = (0..4)
        .map(|n| format!("font {n} ").repeat(1000).into_bytes())
        .collect();
    let fonts: Vec<(&str, &[u8])> = names
        .iter()
        .zip(&contents)
        .map(|(name, font)| (name.as_str(), font.as_slice()))
        .collect();
    common::store_as_heat(&f, &with_fonts(temp.path(), &fonts)).await;
    let attachments = (0..4)
        .map(|n| MediaAttachment {
            index: 3 + n,
            file_name: Some(format!("font{n}.ttf")),
            mime_type: Some("font/ttf".to_owned()),
            ..MediaAttachment::default()
        })
        .collect();
    let media = ItemMedia {
        item: f.heat.id,
        streams: Vec::new(),
        chapters: Vec::new(),
        attachments,
    };
    f.database
        .items()
        .save_media(&[&media])
        .await
        .expect("media");
    let id = f.heat.id.as_uuid();
    let hyphenated = id.hyphenated().to_string();
    let folder = f
        .data_path
        .join("attachments")
        .join(&hyphenated[..2])
        .join(&hyphenated);
    let simple = id.simple().to_string();

    // An extraction is running on the folder.
    let running = f.state.media.attachment_extractions.turn(folder).await;
    let mut requests = Vec::new();
    for n in 0..4 {
        let app = f.app.clone();
        let uri = format!("/Videos/{simple}/{simple}/Attachments/{}", 3 + n);
        requests.push(tokio::spawn(async move {
            let request = Request::builder()
                .uri(uri)
                .body(Body::empty())
                .expect("request");
            let response = app.oneshot(request).await.expect("infallible");
            let status = response.status();
            let bytes = body::to_bytes(response.into_body(), usize::MAX)
                .await
                .expect("body");
            (status, bytes.to_vec())
        }));
    }
    let mut requests = requests.into_iter();
    let mut first = requests.next().expect("four requests");
    let waited = tokio::time::timeout(std::time::Duration::from_secs(3), &mut first).await;
    assert!(waited.is_err(), "the requests wait for it");
    drop(running);
    for (n, request) in std::iter::once(first).chain(requests).enumerate() {
        let (status, body) = request.await.expect("the request ran");
        assert_eq!(status, StatusCode::OK, "font {n}");
        assert_eq!(body, contents[n], "font {n}");
    }
}
