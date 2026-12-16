//! P23.4e: a video without a primary image gets one of its frames
//! through the picture queue ("Screen Grabber"). Real jellyfin-ffmpeg
//! makes the source (skipped when it is not installed).

use std::time::Duration;

use axum::body::Body;
use axum::http::Request;
use axum::http::StatusCode;
use foxden_core::ImageSource;
use foxden_core::ImageType;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;
use tower::ServiceExt;

use crate::common;

#[foxden_test_database::test]
async fn a_video_without_a_primary_shows_a_frame(pool: PgPool) {
    let Some(f) = common::fixture_with_real_ffmpeg(pool).await else {
        return;
    };
    let folder = tempfile::tempdir().expect("temp dir");
    let source = common::make_source(folder.path(), 10);
    common::store_as_heat(&f, &source).await;
    let state = f.state.clone();
    let worker = tokio::spawn(async move { foxden_api::run_picture_queue(&state).await });
    let uri = format!("/Items/{}/Refresh", f.heat.id);
    let (status, body) = common::post(&f, "admin-token", &uri, &json!(null)).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let mut tags = Value::Null;
    for _ in 0..600 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let (_, body) = common::get(&f, "admin-token", &format!("/Items/{}", f.heat.id)).await;
        let dto: Value = serde_json::from_str(&body).expect("JSON");
        tags = dto["ImageTags"].clone();
        if tags.get("Primary").is_some() {
            break;
        }
    }
    worker.abort();
    assert!(tags.get("Primary").is_some(), "a primary image: {tags}");
    let heat = f
        .database
        .items()
        .get(f.heat.id)
        .await
        .expect("reads")
        .expect("Heat");
    let image = heat
        .images
        .iter()
        .find(|image| image.kind == ImageType::Primary)
        .expect("the frame");
    assert_eq!(image.source, ImageSource::Embedded);
    assert!(image.path.ends_with("frame.jpg"), "{}", image.path);
    assert_eq!((image.width, image.height), (640, 360), "the video's size");
    let uri = format!("/Items/{}/Images/Primary", f.heat.id);
    let request = Request::get(uri).body(Body::empty()).expect("request");
    let answer = f.app.clone().oneshot(request).await.expect("answer");
    assert_eq!(answer.status(), StatusCode::OK, "served");
}
