//! Subtitle upload and delete (ADR 0023): uploads land in the item's
//! metadata folder, a deleted media-folder sidecar is hidden but kept, and
//! the item's streams are probed again at once.

use crate::common;

use std::path::Path;
use std::path::PathBuf;

use axum::http::Method;
use axum::http::StatusCode;
use base64::Engine;
use foxden_core::FileData;
use foxden_core::MediaStream;
use foxden_core::MediaType;
use serde_json::json;
use sqlx::PgPool;
use tempfile::TempDir;

use common::Fixture;

fn media(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata/media")
        .join(name)
}

/// Heat as `Heat.mkv` with `Heat.en.srt` beside it in a folder of its
/// own; its streams are not stored yet.
async fn heat_with_sidecar(f: &Fixture) -> TempDir {
    let folder = tempfile::tempdir().expect("media folder");
    let video = folder.path().join("Heat.mkv");
    std::fs::copy(media("h264_aac_subs.mkv"), &video).expect("video");
    std::fs::write(
        folder.path().join("Heat.en.srt"),
        "1\n00:00:01,000 --> 00:00:02,000\nHello\n",
    )
    .expect("sidecar");
    let mut heat = f.heat.clone();
    heat.media_type = Some(MediaType::Video);
    heat.path = Some(video.to_string_lossy().into_owned());
    heat.file = Some(FileData::default());
    f.database.items().save(&heat).await.expect("heat");
    folder
}

async fn streams(f: &Fixture) -> Vec<MediaStream> {
    let mut media = f
        .database
        .items()
        .media_of(&[f.heat.id])
        .await
        .expect("media");
    media
        .remove(&f.heat.id)
        .map(|media| media.streams)
        .unwrap_or_default()
}

/// The index of the stream from the file at `path`.
fn index_of(streams: &[MediaStream], path: &Path) -> i32 {
    let path = path.to_string_lossy();
    streams
        .iter()
        .find(|stream| stream.path.as_deref() == Some(path.as_ref()))
        .unwrap_or_else(|| panic!("a stream from {path}"))
        .index
}

fn upload_body(language: &str, format: &str) -> serde_json::Value {
    let data = base64::engine::general_purpose::STANDARD
        .encode("1\n00:00:01,000 --> 00:00:02,000\nBonjour\n");
    json!({
        "Language": language,
        "Format": format,
        "IsForced": true,
        "IsHearingImpaired": false,
        "Data": data,
    })
}

#[foxden_test_database::test]
async fn upload_and_delete(pool: PgPool) {
    let f = common::fixture(pool).await;
    let folder = heat_with_sidecar(&f).await;
    let heat = f.heat.id.as_uuid();
    let uri = format!("/Videos/{heat}/Subtitles");

    let (status, body) = common::post(&f, "key-token", &uri, &upload_body("FR", "SRT")).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let hex = heat.simple().to_string();
    let metadata = f
        .data_path
        .parent()
        .expect("data folder")
        .join("metadata/library")
        .join(&hex[..2])
        .join(&hex);
    let uploaded = metadata.join("Heat.fr.forced.srt");
    assert!(uploaded.exists(), "saved in the metadata folder");
    assert!(
        !folder.path().join("Heat.fr.forced.srt").exists(),
        "not beside the media"
    );
    let (status, _) = common::post(&f, "key-token", &uri, &upload_body("fr", "srt")).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(
        metadata.join("Heat.fr.forced.0.srt").exists(),
        "Jellyfin's counter"
    );

    let found = streams(&f).await;
    let sidecar = folder.path().join("Heat.en.srt");
    assert_eq!(
        found.iter().filter(|stream| stream.is_external).count(),
        3,
        "the sidecar and both uploads, probed at once"
    );
    let upload_stream = found
        .iter()
        .find(|stream| stream.path.as_deref() == Some(uploaded.to_string_lossy().as_ref()))
        .expect("the upload's stream");
    assert_eq!(upload_stream.language.as_deref(), Some("fra"));
    assert!(upload_stream.flags.is_forced);

    let delete = |index: i32| format!("/Videos/{heat}/Subtitles/{index}");
    let (status, _) = common::send(
        &f,
        Method::DELETE,
        "key-token",
        &delete(index_of(&found, &sidecar)),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(sidecar.exists(), "the media folder is not touched");
    let found = streams(&f).await;
    assert!(
        found
            .iter()
            .all(|stream| stream.path.as_deref() != Some(sidecar.to_string_lossy().as_ref())),
        "the sidecar is hidden"
    );
    let stored = f
        .database
        .items()
        .get(f.heat.id)
        .await
        .expect("query")
        .expect("heat");
    assert_eq!(
        stored.file.expect("file").hidden_sidecars,
        [sidecar.to_string_lossy().into_owned()]
    );

    let (status, _) = common::send(
        &f,
        Method::DELETE,
        "key-token",
        &delete(index_of(&found, &uploaded)),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(!uploaded.exists(), "an upload's file is deleted");

    let embedded = streams(&f)
        .await
        .iter()
        .find(|stream| !stream.is_external && stream.kind == foxden_core::MediaStreamType::Subtitle)
        .expect("an embedded subtitle")
        .index;
    let (status, _) = common::send(&f, Method::DELETE, "key-token", &delete(embedded), None).await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "an embedded stream has no file"
    );
}

#[foxden_test_database::test]
async fn upload_errors(pool: PgPool) {
    let f = common::fixture(pool).await;
    let _folder = heat_with_sidecar(&f).await;
    let heat = f.heat.id.as_uuid();
    let uri = format!("/Videos/{heat}/Subtitles");
    let (status, _) = common::post(&f, "key-token", &uri, &upload_body("fr", "txt")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "not a subtitle format");
    let (status, _) = common::post(&f, "key-token", &uri, &upload_body("../fr", "srt")).await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "a language naming a folder"
    );
    let other = uuid::Uuid::from_u128(0x5eed);
    let (status, _) = common::post(
        &f,
        "key-token",
        &format!("/Videos/{other}/Subtitles"),
        &upload_body("fr", "srt"),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = common::post(&f, "admin-token", &uri, &upload_body("fr", "srt")).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "without subtitle management");
}
