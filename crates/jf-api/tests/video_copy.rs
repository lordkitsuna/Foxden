//! ADR 0019 layer 3 through PlaybackInfo: a transcode needed only for the
//! audio asks for the source video codec first, so the video is copied.

mod common;

use std::sync::Arc;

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
use common::fixture;
use common::get;
use common::post;

/// Heat as HEVC with a single TrueHD track.
async fn hevc_heat(f: &Fixture) {
    let mut heat = f.heat.clone();
    heat.media_type = Some(MediaType::Video);
    heat.file = Some(FileData {
        container: Some("mkv".to_owned()),
        total_bitrate: Some(5_000_000),
        ..FileData::default()
    });
    f.database.items().save(&heat).await.expect("heat");
    let mut video = MediaStream::new(0, MediaStreamType::Video);
    video.codec = Some("hevc".to_owned());
    let mut audio = MediaStream::new(1, MediaStreamType::Audio);
    audio.codec = Some("truehd".to_owned());
    audio.flags.is_default = true;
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

/// Plays HEVC and H.264 in Matroska, transcodes to H.264 in HLS.
fn profile() -> Value {
    json!({"DeviceProfile": {
        "DirectPlayProfiles": [{"Container": "mkv", "Type": "Video", "VideoCodec": "hevc,h264", "AudioCodec": "ac3,aac"}],
        "TranscodingProfiles": [{
            "Container": "ts", "Type": "Video", "VideoCodec": "h264", "AudioCodec": "aac",
            "Protocol": "hls", "Context": "Streaming"
        }]
    }})
}

/// The transcoding URL and the play session.
async fn decide(f: &Fixture, query: &str) -> (String, String) {
    let uri = format!("/Items/{}/PlaybackInfo{query}", f.heat.id);
    let (status, body) = post(f, "admin-token", &uri, &profile()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let info: Value = serde_json::from_str(&body).expect("JSON");
    let url = info["MediaSources"][0]["TranscodingUrl"]
        .as_str()
        .expect("transcoded")
        .to_owned();
    (
        url,
        info["PlaySessionId"].as_str().expect("session").to_owned(),
    )
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn the_video_is_copied(pool: PgPool) {
    let f = fixture(pool).await;
    hevc_heat(&f).await;
    let (url, session) = decide(&f, "").await;
    assert!(url.contains("&VideoCodec=hevc,h264&"), "{url}");
    assert!(
        url.contains("&TranscodeReasons=AudioCodecNotSupported"),
        "{url}"
    );
    let (_, body) = get(
        &f,
        "admin-token",
        &format!("/rs/Playback/Decisions?playSessionId={session}"),
    )
    .await;
    let records: Value = serde_json::from_str(&body).expect("JSON");
    assert_eq!(records["Items"][0]["Layers"], json!(["VideoCopy"]));
    assert_eq!(records["Items"][0]["Bolder"], json!(["VideoCopy:ts:hevc"]));
    let (url, _) = decide(&f, "?enableDirectPlay=false").await;
    assert!(
        url.contains("&VideoCodec=h264&"),
        "the failed copy is learned: {url}"
    );
    let (url, _) = decide(&f, "").await;
    assert!(
        url.contains("&VideoCodec=h264&"),
        "faithful from now on: {url}"
    );
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn switched_off(pool: PgPool) {
    let mut f = fixture(pool).await;
    hevc_heat(&f).await;
    let dirs = tempfile::tempdir().expect("config");
    std::fs::write(dirs.path().join("extensions.toml"), "VideoCopy = false\n").expect("written");
    let config = Arc::new(ConfigStore::open(dirs.path()).expect("config"));
    let mut server = (*config.server()).clone();
    server.is_startup_wizard_completed = true;
    config.save_server(server).expect("saved");
    let mut state = AppState::new(
        config,
        f.database.clone(),
        Arc::new(ServerIdentity::with_id(common::SERVER_ID.to_owned())),
        Arc::new(ServerEnvironment::for_dir(dirs.path())),
    );
    common::with_ffmpeg_found(&mut state);
    f.app = jf_api::api_router(state);
    let (url, _) = decide(&f, "").await;
    assert!(
        url.contains("&VideoCodec=h264&"),
        "Jellyfin re-encodes the HEVC video: {url}"
    );
}
