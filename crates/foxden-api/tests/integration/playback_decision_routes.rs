//! Playback decision records (ADR 0019): written by PlaybackInfo and
//! universal audio, listed by `/foxden/Playback/Decisions`.

use crate::common;

use std::sync::Arc;

use axum::http::StatusCode;
use foxden_api::AppState;
use foxden_api::ConfigStore;
use foxden_api::ServerEnvironment;
use foxden_core::FileData;
use foxden_core::ItemKind;
use foxden_core::MediaStream;
use foxden_core::MediaStreamType;
use foxden_core::MediaType;
use foxden_core::ServerIdentity;
use foxden_db::ItemMedia;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;

use common::Fixture;

const DECISIONS: &str = "/foxden/Playback/Decisions";

fn parse(body: &str) -> Value {
    serde_json::from_str(body).expect("JSON")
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

fn profile(container: &str) -> Value {
    json!({"DeviceProfile": {
        "DirectPlayProfiles": [{"Container": container, "Type": "Video", "VideoCodec": "h264", "AudioCodec": "ac3"}],
        "TranscodingProfiles": [{
            "Container": "ts", "Type": "Video", "VideoCodec": "h264", "AudioCodec": "aac,ac3",
            "Protocol": "hls", "Context": "Streaming"
        }]
    }})
}

/// Posts PlaybackInfo for Heat; the play session id.
async fn play(f: &Fixture, container: &str) -> String {
    let uri = format!("/Items/{}/PlaybackInfo", f.heat.id);
    let (status, body) = common::post(f, "admin-token", &uri, &profile(container)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    parse(&body)["PlaySessionId"]
        .as_str()
        .expect("session")
        .to_owned()
}

async fn decisions(f: &Fixture, query: &str) -> Vec<Value> {
    let (status, body) = common::get(f, "admin-token", &format!("{DECISIONS}{query}")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let page = parse(&body);
    let items = page["Items"].as_array().expect("items").clone();
    assert_eq!(
        page["TotalRecordCount"],
        items.len(),
        "the count matches the page"
    );
    items
}

#[foxden_test_database::test]
async fn playback_info_records(pool: PgPool) {
    let f = common::fixture(pool).await;
    surround_heat(&f).await;
    let (status, _) = common::get(
        &f,
        "admin-token",
        &format!("/Items/{}/PlaybackInfo", f.heat.id),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        decisions(&f, "").await.is_empty(),
        "no profile, no decision"
    );
    let direct = play(&f, "mkv").await;
    let transcoded = play(&f, "mp4").await;
    let rows = decisions(&f, "").await;
    assert_eq!(rows.len(), 2);
    let heat = f.heat.id.as_uuid().simple().to_string();
    let newest = &rows[0];
    assert_eq!(newest["PlaySessionId"], transcoded.as_str());
    assert_eq!(newest["PlayMethod"], "Transcode");
    assert_eq!(newest["TranscodeReasons"], json!(["ContainerNotSupported"]));
    assert_eq!(newest["Layers"], json!([]));
    assert_eq!(newest["ItemId"], heat.as_str());
    assert_eq!(newest["MediaSourceId"], heat.as_str());
    assert_eq!(newest["UserId"], f.users[0].simple().to_string().as_str());
    assert_eq!(newest["DeviceId"], "admin-dev");
    assert!(
        newest["DecidedAt"]
            .as_str()
            .is_some_and(|date| date.ends_with('Z'))
    );
    assert_eq!(rows[1]["PlaySessionId"], direct.as_str());
    assert_eq!(
        (rows[1]["PlayMethod"].as_str(), &rows[1]["TranscodeReasons"]),
        (Some("DirectPlay"), &json!([]))
    );
    let on = json!({"Enabled": true});
    assert_eq!(
        common::post(&f, "admin-token", "/foxden/Playback/StereoDownmix", &on)
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    let stereo = play(&f, "mkv").await;
    let rows = decisions(&f, &format!("?playSessionId={stereo}")).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["Layers"], json!(["StereoDownmix"]));
    assert_eq!(
        rows[0]["TranscodeReasons"],
        json!(["AudioChannelsNotSupported"])
    );
}

#[foxden_test_database::test]
async fn filters_and_access(pool: PgPool) {
    let f = common::fixture(pool).await;
    surround_heat(&f).await;
    play(&f, "mkv").await;
    play(&f, "mkv").await;
    for (query, count) in [
        (format!("?deviceId=admin-dev&userId={}", f.users[0]), 2),
        (format!("?itemId={}", f.heat.id), 2),
        (format!("?itemId={}", f.alien.id), 0),
        (format!("?userId={}", f.users[1]), 0),
        ("?deviceId=tv".to_owned(), 0),
        ("?limit=1".to_owned(), 1),
    ] {
        assert_eq!(decisions(&f, &query).await.len(), count, "{query}");
    }
    for query in ["?limit=0", "?limit=1001", "?limit=x", "?userId=x"] {
        let (status, _) = common::get(&f, "admin-token", &format!("{DECISIONS}{query}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}");
    }
    assert_eq!(
        common::get(&f, "erin-token", DECISIONS).await.0,
        StatusCode::FORBIDDEN,
        "administrators only"
    );
    assert_eq!(
        common::get(&f, "key-token", DECISIONS).await.0,
        StatusCode::OK
    );
}

#[foxden_test_database::test]
async fn universal_audio_records(pool: PgPool) {
    let f = common::fixture(pool).await;
    let mut song = common::item(ItemKind::Audio, "/music/song.flac", "Song", Some(&f.movies));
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
    let (status, _) = common::get(
        &f,
        "admin-token",
        &format!("/Audio/{}/universal?container=flac", song.id),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "no file on disk");
    let rows = decisions(&f, &format!("?itemId={}", song.id)).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["PlayMethod"], "DirectPlay");
}

#[foxden_test_database::test]
async fn switched_off(pool: PgPool) {
    let mut f = common::fixture(pool).await;
    surround_heat(&f).await;
    let dirs = tempfile::tempdir().expect("config");
    std::fs::write(
        dirs.path().join("extensions.toml"),
        // SafeRetry stores the decisions it learns from (ADR 0019).
        "DecisionRecords = false\nSafeRetry = false\n",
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
    f.app = foxden_api::api_router(state);
    play(&f, "mkv").await;
    assert_eq!(
        common::get(&f, "admin-token", DECISIONS).await.0,
        StatusCode::NOT_FOUND
    );
    let stored: i64 = sqlx::query_scalar("SELECT count(*) FROM playback_decisions")
        .fetch_one(f.database.pool())
        .await
        .expect("count");
    assert_eq!(stored, 0, "nothing recorded");
}
