//! ADR 0019 item 8: an administrator's per-device settings over the
//! profile, through `/rs/Playback/DeviceOverrides` and PlaybackInfo.

use crate::common;

use std::sync::Arc;

use axum::http::Method;
use axum::http::StatusCode;
use jf_api::AppState;
use jf_api::ConfigStore;
use jf_api::ServerEnvironment;
use jf_core::FileData;
use jf_core::MediaStream;
use jf_core::MediaStreamType;
use jf_core::MediaType;
use jf_core::ServerIdentity;
use jf_db::ItemMedia;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;

use common::Fixture;

const OVERRIDES: &str = "/rs/Playback/DeviceOverrides";

/// Heat as `video` with one `audio` track of `channels`, 5 Mbps.
async fn heat(f: &Fixture, video: &str, audio: &str, channels: i32) {
    let mut heat = f.heat.clone();
    heat.media_type = Some(MediaType::Video);
    heat.file = Some(FileData {
        container: Some("mkv".to_owned()),
        total_bitrate: Some(5_000_000),
        ..FileData::default()
    });
    f.database.items().save(&heat).await.expect("heat");
    let mut video_stream = MediaStream::new(0, MediaStreamType::Video);
    video_stream.codec = Some(video.to_owned());
    let mut audio_stream = MediaStream::new(1, MediaStreamType::Audio);
    audio_stream.codec = Some(audio.to_owned());
    audio_stream.audio.channels = Some(channels);
    let media = ItemMedia {
        item: heat.id,
        streams: vec![video_stream, audio_stream],
        chapters: Vec::new(),
        attachments: Vec::new(),
    };
    f.database
        .items()
        .save_media(&[&media])
        .await
        .expect("media");
}

/// Plays h264 with AAC or AC-3 in Matroska directly, up to 20 Mbps.
fn profile(max_bitrate: i32) -> Value {
    json!({"DeviceProfile": {
        "MaxStreamingBitrate": max_bitrate,
        "DirectPlayProfiles": [{"Container": "mkv", "Type": "Video", "VideoCodec": "h264,hevc", "AudioCodec": "aac,ac3"}],
        "TranscodingProfiles": [{
            "Container": "ts", "Type": "Video", "VideoCodec": "h264", "AudioCodec": "aac",
            "Protocol": "hls", "Context": "Streaming"
        }]
    }})
}

/// The first source and the decision's record.
async fn decide(f: &Fixture, query: &str, max_bitrate: i32) -> (Value, Value) {
    let uri = format!("/Items/{}/PlaybackInfo{query}", f.heat.id);
    let (status, body) = common::post(f, "admin-token", &uri, &profile(max_bitrate)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let info: Value = serde_json::from_str(&body).expect("JSON");
    let session = info["PlaySessionId"].as_str().expect("session");
    let (_, body) = common::get(
        f,
        "admin-token",
        &format!("/rs/Playback/Decisions?playSessionId={session}"),
    )
    .await;
    let records: Value = serde_json::from_str(&body).expect("JSON");
    (info["MediaSources"][0].clone(), records["Items"][0].clone())
}

async fn set(f: &Fixture, settings: &Value) {
    let (status, body) = common::post(f, "admin-token", OVERRIDES, settings).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn routes(pool: PgPool) {
    let f = common::fixture(pool).await;
    let settings =
        json!({"DeviceId": "tv", "MaxAudioChannels": 2, "DisabledLayers": ["VideoCopy"]});
    set(&f, &settings).await;
    let (status, body) = common::get(&f, "admin-token", OVERRIDES).await;
    assert_eq!(status, StatusCode::OK);
    let page: Value = serde_json::from_str(&body).expect("JSON");
    assert_eq!(
        page,
        json!({"Items": [{"DeviceId": "tv", "DirectPlay": [], "MaxAudioChannels": 2, "DisabledLayers": ["VideoCopy"]}],
               "TotalRecordCount": 1})
    );
    let (_, body) = common::get(&f, "admin-token", &format!("{OVERRIDES}?deviceId=phone")).await;
    assert_eq!(
        serde_json::from_str::<Value>(&body).expect("JSON")["TotalRecordCount"],
        0
    );
    for wrong in [
        json!({"MaxAudioChannels": 2}),
        json!({"DeviceId": "tv", "DirectPlay": [{"Container": "mkv", "Type": "Photo"}]}),
        json!({"DeviceId": "tv", "MaxStreamingBitrate": 0}),
    ] {
        let (status, body) = common::post(&f, "admin-token", OVERRIDES, &wrong).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{wrong}: {body}");
    }
    assert_eq!(
        common::post(&f, "erin-token", OVERRIDES, &settings).await.0,
        StatusCode::FORBIDDEN
    );
    let delete = format!("{OVERRIDES}?deviceId=tv");
    assert_eq!(
        common::send(&f, Method::DELETE, "admin-token", &delete, None)
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        common::send(&f, Method::DELETE, "admin-token", &delete, None)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        common::send(&f, Method::DELETE, "admin-token", OVERRIDES, None)
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn relaxing_and_the_safe_retry(pool: PgPool) {
    let f = common::fixture(pool).await;
    heat(&f, "hevc", "truehd", 2).await;
    assert_eq!(
        decide(&f, "", 20_000_000).await.0["SupportsDirectPlay"],
        false,
        "TrueHD"
    );
    let extra = json!({"DeviceId": "admin-dev", "DirectPlay": [{"Container": "mkv", "VideoCodec": "hevc", "AudioCodec": "truehd"}]});
    set(&f, &extra).await;
    let (source, record) = decide(&f, "", 20_000_000).await;
    assert_eq!(
        source["SupportsDirectPlay"], true,
        "the administrator says it plays"
    );
    assert_eq!(record["Layers"], json!(["DeviceOverride"]));
    assert_eq!(record["Bolder"], json!(["DeviceOverride:mkv:hevc:truehd"]));
    decide(&f, "?enableDirectPlay=false", 20_000_000).await;
    let (source, record) = decide(&f, "", 20_000_000).await;
    assert_eq!(
        source["SupportsDirectPlay"], false,
        "it failed: the relaxation is taken back"
    );
    assert_eq!(
        record["Bolder"],
        json!(["VideoCopy:ts:hevc"]),
        "no DeviceOverride any more; the transcode copies the video"
    );
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn a_higher_bitrate(pool: PgPool) {
    let f = common::fixture(pool).await;
    heat(&f, "h264", "aac", 2).await;
    assert_eq!(
        decide(&f, "", 2_000_000).await.0["SupportsDirectPlay"],
        false,
        "over 2 Mbps"
    );
    set(
        &f,
        &json!({"DeviceId": "admin-dev", "MaxStreamingBitrate": 20_000_000}),
    )
    .await;
    let (source, record) = decide(&f, "", 2_000_000).await;
    assert_eq!(source["SupportsDirectPlay"], true);
    assert_eq!(record["Bolder"], json!(["DeviceOverride:mkv:h264:aac"]));
    set(
        &f,
        &json!({"DeviceId": "admin-dev", "MaxStreamingBitrate": 3_000_000}),
    )
    .await;
    let (source, record) = decide(&f, "", 2_000_000).await;
    assert_eq!(source["SupportsDirectPlay"], false, "still over 3 Mbps");
    assert_eq!(record["Layers"], json!(["DeviceOverride"]));
    assert_eq!(
        record["Bolder"],
        json!([]),
        "a relaxation that played nothing directly"
    );
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn a_layer_turned_off(pool: PgPool) {
    let f = common::fixture(pool).await;
    heat(&f, "h264", "truehd", 2).await;
    let mut video = MediaStream::new(0, MediaStreamType::Video);
    video.codec = Some("h264".to_owned());
    let mut truehd = MediaStream::new(1, MediaStreamType::Audio);
    truehd.codec = Some("truehd".to_owned());
    truehd.flags.is_default = true;
    let mut ac3 = MediaStream::new(2, MediaStreamType::Audio);
    ac3.codec = Some("ac3".to_owned());
    let media = ItemMedia {
        item: f.heat.id,
        streams: vec![video, truehd, ac3],
        chapters: Vec::new(),
        attachments: Vec::new(),
    };
    f.database
        .items()
        .save_media(&[&media])
        .await
        .expect("media");
    assert_eq!(
        decide(&f, "", 20_000_000).await.0["SupportsDirectPlay"],
        true,
        "the AC-3 track"
    );
    set(
        &f,
        &json!({"DeviceId": "admin-dev", "DisabledLayers": ["CompatibleAudioTrack"]}),
    )
    .await;
    assert_eq!(
        decide(&f, "", 20_000_000).await.0["SupportsDirectPlay"],
        false,
        "off for this device"
    );
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn tightening(pool: PgPool) {
    let f = common::fixture(pool).await;
    heat(&f, "hevc", "ac3", 6).await;
    assert_eq!(
        decide(&f, "", 20_000_000).await.0["SupportsDirectPlay"],
        true
    );
    set(&f, &json!({"DeviceId": "admin-dev", "MaxAudioChannels": 2})).await;
    let (source, record) = decide(&f, "", 20_000_000).await;
    assert_eq!(
        source["SupportsDirectPlay"], false,
        "six channels on a stereo device"
    );
    let url = source["TranscodingUrl"].as_str().expect("transcoded");
    assert!(url.contains("AudioChannelsNotSupported"), "{url}");
    assert!(
        url.contains("&VideoCodec=hevc,h264&"),
        "the video is copied: {url}"
    );
    assert_eq!(
        record["Bolder"],
        json!(["VideoCopy:ts:hevc"]),
        "tightening is not bolder"
    );
    set(
        &f,
        &json!({"DeviceId": "admin-dev", "MaxAudioChannels": 2, "DisabledLayers": ["VideoCopy"]}),
    )
    .await;
    let (source, _) = decide(&f, "", 20_000_000).await;
    let url = source["TranscodingUrl"].as_str().expect("transcoded");
    assert!(
        url.contains("&VideoCodec=h264&"),
        "VideoCopy off for this device: {url}"
    );
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn switched_off(pool: PgPool) {
    let mut f = common::fixture(pool).await;
    heat(&f, "h264", "aac", 2).await;
    set(
        &f,
        &json!({"DeviceId": "admin-dev", "MaxStreamingBitrate": 20_000_000}),
    )
    .await;
    let dirs = tempfile::tempdir().expect("config");
    std::fs::write(
        dirs.path().join("extensions.toml"),
        "DeviceOverrides = false\n",
    )
    .expect("written");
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
    f.app = jf_api::api_router(state);
    assert_eq!(
        decide(&f, "", 2_000_000).await.0["SupportsDirectPlay"],
        false,
        "the settings are ignored"
    );
    assert_eq!(
        common::get(&f, "admin-token", OVERRIDES).await.0,
        StatusCode::NOT_FOUND
    );
}
