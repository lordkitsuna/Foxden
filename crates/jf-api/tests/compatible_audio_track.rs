//! ADR 0019 layer 1 through PlaybackInfo: a same-language track that
//! plays directly replaces a default track that would be transcoded.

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

fn track(index: i32, codec: &str, language: &str, is_default: bool) -> MediaStream {
    let mut stream = MediaStream::new(index, MediaStreamType::Audio);
    stream.codec = Some(codec.to_owned());
    stream.language = Some(language.to_owned());
    stream.flags.is_default = is_default;
    stream
}

/// Heat as a remux: h264, TrueHD (default) and AC-3 in English, AC-3 in
/// French.
async fn remux_heat(f: &Fixture) {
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
    let media = ItemMedia {
        item: heat.id,
        streams: vec![
            video,
            track(1, "truehd", "eng", true),
            track(2, "ac3", "eng", false),
            track(3, "ac3", "fre", false),
        ],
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
            "Container": "ts", "Type": "Video", "VideoCodec": "h264", "AudioCodec": "aac",
            "Protocol": "hls", "Context": "Streaming"
        }]
    }})
}

async fn decide(f: &Fixture, query: &str) -> Value {
    let uri = format!("/Items/{}/PlaybackInfo{query}", f.heat.id);
    let (status, body) = post(f, "admin-token", &uri, &profile()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    serde_json::from_str(&body).expect("JSON")
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn plays_the_compatible_track(pool: PgPool) {
    let f = fixture(pool).await;
    remux_heat(&f).await;
    let info = decide(&f, "").await;
    let source = &info["MediaSources"][0];
    assert_eq!(source["SupportsDirectPlay"], true);
    assert_eq!(
        source["DefaultAudioStreamIndex"], 2,
        "the English AC-3 track"
    );
    assert!(source.get("TranscodingUrl").is_none());
    let session = info["PlaySessionId"].as_str().expect("session");
    let (_, body) = get(
        &f,
        "admin-token",
        &format!("/rs/Playback/Decisions?playSessionId={session}"),
    )
    .await;
    let records: Value = serde_json::from_str(&body).expect("JSON");
    assert_eq!(
        records["Items"][0]["Layers"],
        json!(["CompatibleAudioTrack"])
    );
    assert_eq!(records["Items"][0]["PlayMethod"], "DirectPlay");
    let chosen = format!(
        "?mediaSourceId={}&audioStreamIndex=1",
        f.heat.id.as_uuid().simple()
    );
    let source = &decide(&f, &chosen).await["MediaSources"][0];
    assert_eq!(
        source["SupportsDirectPlay"], false,
        "the client's choice stands"
    );
    assert_eq!(source["DefaultAudioStreamIndex"], 1);
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn switched_off(pool: PgPool) {
    let mut f = fixture(pool).await;
    remux_heat(&f).await;
    let dirs = tempfile::tempdir().expect("config");
    std::fs::write(
        dirs.path().join("extensions.toml"),
        "CompatibleAudioTrack = false\n",
    )
    .expect("written");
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
    let source = &decide(&f, "").await["MediaSources"][0];
    assert_eq!(source["SupportsDirectPlay"], false, "Jellyfin's decision");
    assert_eq!(source["DefaultAudioStreamIndex"], 1);
    let url = source["TranscodingUrl"].as_str().expect("transcoded");
    assert!(url.contains("AudioCodecNotSupported"), "{url}");
}
