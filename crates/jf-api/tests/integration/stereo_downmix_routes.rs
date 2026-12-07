//! ADR 0011's stereo downmix preference: `/rs/Playback/StereoDownmix` and
//! its effect on playback decisions.

use crate::common;

use std::sync::Arc;

use axum::http::Method;
use axum::http::StatusCode;
use jf_api::AppState;
use jf_api::ConfigStore;
use jf_api::ServerEnvironment;
use jf_core::FileData;
use jf_core::ItemKind;
use jf_core::MediaStream;
use jf_core::MediaStreamType;
use jf_core::MediaType;
use jf_core::ServerIdentity;
use jf_db::ItemMedia;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;

use common::Fixture;

const URI: &str = "/rs/Playback/StereoDownmix";

fn setting(body: &str) -> Value {
    serde_json::from_str(body).expect("JSON")
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn setting_per_device(pool: PgPool) {
    let f = common::fixture(pool).await;
    let (status, body) = common::get(&f, "admin-token", URI).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        setting(&body),
        json!({"DeviceId": "admin-dev", "Enabled": false})
    );
    let (status, _) = common::post(&f, "admin-token", URI, &json!({"Enabled": true})).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(
        setting(&common::get(&f, "admin-token", URI).await.1)["Enabled"],
        true
    );
    let tv = json!({"DeviceId": "tv", "Enabled": true});
    assert_eq!(
        common::post(&f, "admin-token", URI, &tv).await.0,
        StatusCode::NO_CONTENT
    );
    let (_, body) = common::get(&f, "admin-token", &format!("{URI}?deviceId=tv")).await;
    assert_eq!(setting(&body), json!({"DeviceId": "tv", "Enabled": true}));
    let (_, body) = common::get(&f, "erin-token", URI).await;
    assert_eq!(setting(&body)["Enabled"], false, "per user");
    let off = json!({"Enabled": false});
    assert_eq!(
        common::post(&f, "admin-token", URI, &off).await.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        setting(&common::get(&f, "admin-token", URI).await.1)["Enabled"],
        false
    );
    assert_eq!(
        common::get(&f, "key-token", URI).await.0,
        StatusCode::FORBIDDEN,
        "API keys have no user"
    );
    let (status, _) = common::send(&f, Method::POST, "admin-token", URI, None).await;
    assert_eq!(
        status,
        StatusCode::UNSUPPORTED_MEDIA_TYPE,
        "a body is required (ASP.NET: 415)"
    );
}

/// Heat as a probed Matroska file with 5.1 AC-3.
async fn surround_heat(f: &Fixture) {
    let mut heat = f.heat.clone();
    heat.media_type = Some(MediaType::Video);
    heat.file = Some(FileData {
        container: Some("mkv".to_owned()),
        total_bitrate: Some(5_000_000),
        ..FileData::default()
    });
    f.database.items().save(&heat).await.expect("heat");
    let mut video = MediaStream::new(0, MediaStreamType::Video);
    video.codec = Some("h264".to_owned());
    let mut audio = MediaStream::new(1, MediaStreamType::Audio);
    audio.codec = Some("ac3".to_owned());
    audio.audio.channels = Some(6);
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

fn profile() -> Value {
    json!({"DeviceProfile": {
        "DirectPlayProfiles": [{"Container": "mkv", "Type": "Video", "VideoCodec": "h264", "AudioCodec": "ac3,aac"}],
        "TranscodingProfiles": [{
            "Container": "ts", "Type": "Video", "VideoCodec": "h264", "AudioCodec": "aac,ac3",
            "Protocol": "hls", "Context": "Streaming", "MaxAudioChannels": "6"
        }]
    }})
}

async fn first_source(f: &Fixture, token: &str) -> Value {
    let uri = format!("/Items/{}/PlaybackInfo", f.heat.id);
    let (status, body) = common::post(f, token, &uri, &profile()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    setting(&body)["MediaSources"][0].clone()
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn decisions(pool: PgPool) {
    let f = common::fixture(pool).await;
    surround_heat(&f).await;
    let tv = json!({"DeviceId": "tv", "Enabled": true});
    assert_eq!(
        common::post(&f, "admin-token", URI, &tv).await.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        first_source(&f, "admin-token").await["SupportsDirectPlay"],
        true,
        "another device"
    );
    let on = json!({"Enabled": true});
    assert_eq!(
        common::post(&f, "admin-token", URI, &on).await.0,
        StatusCode::NO_CONTENT
    );
    let source = first_source(&f, "admin-token").await;
    assert_eq!(source["SupportsDirectPlay"], false);
    let url = source["TranscodingUrl"].as_str().expect("transcoded");
    assert!(
        url.contains("&TranscodeReasons=AudioChannelsNotSupported"),
        "only the audio: {url}"
    );
    assert!(
        url.contains("&VideoCodec=h264&") && url.contains("TranscodingMaxAudioChannels=2"),
        "{url}"
    );
    assert_eq!(
        source["MediaStreams"][1]["Channels"], 2,
        "the stereo track it gets"
    );
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn universal_audio(pool: PgPool) {
    let f = common::fixture(pool).await;
    let folder = tempfile::tempdir().expect("folder");
    let path = folder.path().join("song.flac");
    std::fs::write(&path, b"flac").expect("file");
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
        total_bitrate: Some(900_000),
        ..FileData::default()
    });
    common::save_under(&f, &song, &f.movies).await;
    let mut track = MediaStream::new(0, MediaStreamType::Audio);
    track.codec = Some("flac".to_owned());
    track.audio.channels = Some(6);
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
    let uri = format!("/Audio/{}/universal?container=flac", song.id);
    assert_eq!(
        common::get(&f, "admin-token", &uri).await.0,
        StatusCode::OK,
        "the file as it is"
    );
    let on = json!({"Enabled": true});
    assert_eq!(
        common::post(&f, "admin-token", URI, &on).await.0,
        StatusCode::NO_CONTENT
    );
    let (status, _) = common::get(&f, "admin-token", &uri).await;
    assert_eq!(
        status,
        StatusCode::INTERNAL_SERVER_ERROR,
        "a stereo transcode (Phase 12)"
    );
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn switched_off(pool: PgPool) {
    let mut f = common::fixture(pool).await;
    surround_heat(&f).await;
    let on = json!({"Enabled": true});
    assert_eq!(
        common::post(&f, "admin-token", URI, &on).await.0,
        StatusCode::NO_CONTENT
    );
    let dirs = tempfile::tempdir().expect("config");
    std::fs::write(
        dirs.path().join("extensions.toml"),
        "StereoDownmix = false\n",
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
    let off = f;
    assert_eq!(
        common::get(&off, "admin-token", URI).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        common::post(&off, "admin-token", URI, &on).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        first_source(&off, "admin-token").await["SupportsDirectPlay"],
        true,
        "the stored choice is ignored"
    );
}
