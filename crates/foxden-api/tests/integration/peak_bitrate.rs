//! ADR 0019 layer 4 through PlaybackInfo: bitrate limits checked against
//! the peak bitrate measured at scan time.

use crate::common;

use std::sync::Arc;

use axum::http::StatusCode;
use foxden_api::AppState;
use foxden_api::ConfigStore;
use foxden_api::ServerEnvironment;
use foxden_core::FileData;
use foxden_core::MediaStream;
use foxden_core::MediaStreamType;
use foxden_core::MediaType;
use foxden_core::ServerIdentity;
use foxden_db::ItemMedia;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;

use common::Fixture;

/// Heat at 6 Mbps on average with `peak` peaks, its video at
/// `video_bitrate` when known.
async fn bursty_heat(f: &Fixture, peak: Option<i32>, video_bitrate: Option<i32>) {
    let mut heat = f.heat.clone();
    heat.media_type = Some(MediaType::Video);
    heat.file = Some(FileData {
        container: Some("mkv".to_owned()),
        total_bitrate: Some(6_000_000),
        peak_bitrate: peak,
        ..FileData::default()
    });
    f.database.items().save(&heat).await.expect("heat");
    let mut video = MediaStream::new(0, MediaStreamType::Video);
    video.codec = Some("h264".to_owned());
    video.bit_rate = video_bitrate;
    let mut audio = MediaStream::new(1, MediaStreamType::Audio);
    audio.codec = Some("aac".to_owned());
    let media = ItemMedia {
        item: heat.id,
        streams: vec![video, audio],
        chapters: Vec::new(),
        attachments: Vec::new(),
    };
    f.database
        .items()
        .save_media(&[&media])
        .await
        .expect("media");
}

/// An 8 Mbps device that plays the file directly.
async fn decide(f: &Fixture) -> Value {
    let profile = json!({"DeviceProfile": {
        "MaxStreamingBitrate": 8_000_000,
        "DirectPlayProfiles": [{"Container": "mkv", "Type": "Video", "VideoCodec": "h264", "AudioCodec": "aac"}],
        "TranscodingProfiles": [{
            "Container": "ts", "Type": "Video", "VideoCodec": "h264", "AudioCodec": "aac",
            "Protocol": "hls", "Context": "Streaming"
        }]
    }});
    let uri = format!("/Items/{}/PlaybackInfo", f.heat.id);
    let (status, body) = common::post(f, "admin-token", &uri, &profile).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    serde_json::from_str(&body).expect("JSON")
}

async fn layers(f: &Fixture, session: &str) -> Value {
    let (_, body) = common::get(
        f,
        "admin-token",
        &format!("/foxden/Playback/Decisions?playSessionId={session}"),
    )
    .await;
    let records: Value = serde_json::from_str(&body).expect("JSON");
    records["Items"][0]["Layers"].clone()
}

#[foxden_test_database::test]
async fn the_peak_counts(pool: PgPool) {
    let f = common::fixture(pool).await;
    bursty_heat(&f, Some(12_000_000), None).await;
    let info = decide(&f).await;
    let source = &info["MediaSources"][0];
    assert_eq!(
        source["SupportsDirectPlay"], false,
        "12 Mbps peaks on an 8 Mbps device"
    );
    assert_eq!(source["Bitrate"], 6_000_000, "the DTO keeps the average");
    let url = source["TranscodingUrl"].as_str().expect("transcoded");
    assert!(url.contains("ContainerBitrateExceedsLimit"), "{url}");
    let session = info["PlaySessionId"].as_str().expect("session");
    assert_eq!(layers(&f, session).await, json!(["PeakBitrate"]));
}

/// The transcode would copy a 5.5 Mbps video, peaks and all: the
/// average's direct play stands, with no reason given.
#[foxden_test_database::test]
async fn copied_peaks_play_directly(pool: PgPool) {
    let f = common::fixture(pool).await;
    bursty_heat(&f, Some(12_000_000), Some(5_500_000)).await;
    let info = decide(&f).await;
    let source = &info["MediaSources"][0];
    assert_eq!(source["SupportsDirectPlay"], true, "{source}");
    assert!(source["TranscodingUrl"].is_null(), "{source}");
    let session = info["PlaySessionId"].as_str().expect("session");
    assert_eq!(layers(&f, session).await, json!([]));
}

#[foxden_test_database::test]
async fn without_a_peak(pool: PgPool) {
    let f = common::fixture(pool).await;
    bursty_heat(&f, None, None).await;
    let info = decide(&f).await;
    assert_eq!(
        info["MediaSources"][0]["SupportsDirectPlay"], true,
        "the average fits"
    );
    let session = info["PlaySessionId"].as_str().expect("session");
    assert_eq!(layers(&f, session).await, json!([]));
}

#[foxden_test_database::test]
async fn switched_off(pool: PgPool) {
    let mut f = common::fixture(pool).await;
    bursty_heat(&f, Some(12_000_000), None).await;
    let dirs = tempfile::tempdir().expect("config");
    std::fs::write(dirs.path().join("extensions.toml"), "PeakBitrate = false\n").expect("written");
    let config = Arc::new(ConfigStore::open(dirs.path()).expect("config"));
    let mut server = (*config.server()).clone();
    server.is_startup_wizard_completed = true;
    config.save_server(server).expect("saved");
    let state = AppState::new(
        config,
        f.database.clone(),
        Arc::new(ServerIdentity::with_id(common::SERVER_ID.to_owned())),
        Arc::new(ServerEnvironment::for_dir(dirs.path())),
    );
    f.app = foxden_api::api_router(state);
    assert_eq!(
        decide(&f).await["MediaSources"][0]["SupportsDirectPlay"],
        true,
        "Jellyfin's average"
    );
}
