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
use jf_core::MediaAttachment;
use jf_db::ItemMedia;
use sqlx::PgPool;
use tower::ServiceExt;

/// `ass_vtt_subs.mkv` with `font.ttf` (holding `font`) attached, in
/// `folder`.
fn with_font(folder: &Path, font: &[u8]) -> PathBuf {
    let font_path = folder.join("font.ttf");
    std::fs::write(&font_path, font).expect("font");
    let path = folder.join("styled.mkv");
    let ffmpeg = common::real_ffmpeg().expect("ffmpeg").ffmpeg;
    let source =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/media/ass_vtt_subs.mkv");
    let status = Command::new(ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
        .arg(source)
        .arg("-attach")
        .arg(&font_path)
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

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn attached_fonts_are_served(pool: PgPool) {
    let Some(f) = common::fixture_with_real_ffmpeg(pool).await else {
        return;
    };
    let temp = tempfile::tempdir().expect("temp dir");
    let font = b"a font, as far as serving goes";
    common::store_as_heat(&f, &with_font(temp.path(), font)).await;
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
