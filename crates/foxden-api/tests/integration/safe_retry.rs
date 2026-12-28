//! ADR 0019's safe retry: a device that fails with the compatible audio
//! track layer learns the limit and gets the faithful decision for media
//! like it.

use crate::common;

use std::sync::Arc;

use axum::http::Method;
use axum::http::StatusCode;
use foxden_api::AppState;
use foxden_api::ConfigStore;
use foxden_api::ServerEnvironment;
use foxden_core::FileData;
use foxden_core::Item;
use foxden_core::MediaStream;
use foxden_core::MediaStreamType;
use foxden_core::MediaType;
use foxden_core::ServerIdentity;
use foxden_db::ItemMedia;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;

use common::Fixture;

const LIMITS: &str = "/foxden/Playback/LearnedLimits";

fn track(index: i32, codec: &str, is_default: bool) -> MediaStream {
    let mut stream = MediaStream::new(index, MediaStreamType::Audio);
    stream.codec = Some(codec.to_owned());
    stream.language = Some("eng".to_owned());
    stream.flags.is_default = is_default;
    stream
}

/// `item` as a Matroska remux: h264, `lossless` (default) and AC-3, both
/// English.
async fn remux(f: &Fixture, item: &Item, lossless: &str) {
    let mut item = item.clone();
    item.media_type = Some(MediaType::Video);
    item.file = Some(FileData {
        container: Some("mkv".to_owned()),
        total_bitrate: Some(5_000_000),
        ..FileData::default()
    });
    f.database.items().save(&item).await.expect("item");
    let mut video = MediaStream::new(0, MediaStreamType::Video);
    video.codec = Some("h264".to_owned());
    let media = ItemMedia {
        item: item.id,
        streams: vec![video, track(1, lossless, true), track(2, "ac3", false)],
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

/// PlaybackInfo for `item`: the session and whether it plays directly.
async fn decide(f: &Fixture, item: &Item, query: &str) -> (String, bool) {
    let uri = format!("/Items/{}/PlaybackInfo{query}", item.id);
    let (status, body) = common::post(f, "admin-token", &uri, &profile()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let info: Value = serde_json::from_str(&body).expect("JSON");
    let session = info["PlaySessionId"].as_str().expect("session").to_owned();
    (
        session,
        info["MediaSources"][0]["SupportsDirectPlay"] == true,
    )
}

async fn learned(f: &Fixture) -> Vec<Value> {
    let (status, body) =
        common::get(f, "admin-token", &format!("{LIMITS}?deviceId=admin-dev")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let page: Value = serde_json::from_str(&body).expect("JSON");
    page["Items"].as_array().expect("items").clone()
}

async fn stop(f: &Fixture, item: &Item, session: &str, position: i64, failed: bool) {
    let report = json!({
        "ItemId": item.id.as_uuid().simple().to_string(),
        "PlaySessionId": session,
        "PositionTicks": position,
        "Failed": failed
    });
    let (status, body) = common::post(f, "admin-token", "/Sessions/Playing/Stopped", &report).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}

#[foxden_test_database::test]
async fn a_retry_takes_the_layer_back(pool: PgPool) {
    let f = common::fixture(pool).await;
    remux(&f, &f.heat, "truehd").await;
    remux(&f, &f.alien, "dts").await;
    let (session, direct) = decide(&f, &f.heat, "").await;
    assert!(direct, "the AC-3 track plays");
    let (_, body) = common::get(
        &f,
        "admin-token",
        &format!("/foxden/Playback/Decisions?playSessionId={session}"),
    )
    .await;
    let records: Value = serde_json::from_str(&body).expect("JSON");
    assert_eq!(
        records["Items"][0]["Bolder"],
        json!(["CompatibleAudioTrack:mkv:truehd>ac3"])
    );
    let (_, direct) = decide(&f, &f.heat, "?enableDirectPlay=false").await;
    assert!(!direct, "the client's fallback");
    let limits = learned(&f).await;
    assert_eq!(limits.len(), 1);
    assert_eq!(limits[0]["Layer"], "CompatibleAudioTrack");
    assert_eq!(limits[0]["Characteristic"], "mkv:truehd>ac3");
    assert_eq!(limits[0]["PlaySessionId"], session.as_str());
    assert!(!decide(&f, &f.heat, "").await.1, "faithful from now on");
    assert!(
        decide(&f, &f.alien, "").await.1,
        "other media still get the layer"
    );
    let reset = format!("{LIMITS}?deviceId=admin-dev");
    assert_eq!(
        common::send(&f, Method::DELETE, "admin-token", &reset, None)
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    assert!(learned(&f).await.is_empty());
    assert!(decide(&f, &f.heat, "").await.1, "reset");
}

#[foxden_test_database::test]
async fn stop_reports(pool: PgPool) {
    let f = common::fixture(pool).await;
    remux(&f, &f.heat, "truehd").await;
    let (session, _) = decide(&f, &f.heat, "").await;
    stop(&f, &f.heat, &session, 30 * 60 * 10_000_000, false).await;
    assert!(learned(&f).await.is_empty(), "watched for half an hour");
    let (session, _) = decide(&f, &f.heat, "").await;
    stop(&f, &f.heat, &session, 2 * 10_000_000, false).await;
    assert_eq!(
        learned(&f).await.len(),
        1,
        "stopped two seconds in, right after the decision"
    );
    let reset = format!(
        "{LIMITS}?deviceId=admin-dev&layer=CompatibleAudioTrack&characteristic=mkv:truehd%3Eac3"
    );
    assert_eq!(
        common::send(&f, Method::DELETE, "admin-token", &reset, None)
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    assert!(learned(&f).await.is_empty(), "that limit only");
    let (session, _) = decide(&f, &f.heat, "").await;
    stop(&f, &f.heat, &session, 30 * 60 * 10_000_000, true).await;
    assert_eq!(learned(&f).await.len(), 1, "Failed");
    let (status, _) = common::send(&f, Method::DELETE, "admin-token", LIMITS, None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "deviceId is required");
    assert_eq!(
        common::get(&f, "erin-token", LIMITS).await.0,
        StatusCode::FORBIDDEN
    );
}

#[foxden_test_database::test]
async fn faithful_decisions_teach_nothing(pool: PgPool) {
    let f = common::fixture(pool).await;
    remux(&f, &f.heat, "ac3").await;
    let (session, direct) = decide(&f, &f.heat, "").await;
    assert!(direct, "the default plays");
    stop(&f, &f.heat, &session, 0, true).await;
    decide(&f, &f.heat, "?enableDirectPlay=false").await;
    assert!(learned(&f).await.is_empty(), "no bolder layer to blame");
}

/// Serves `f` from a configuration whose `extensions.toml` is
/// `extensions`; the folder, to keep while `f` is used.
fn with_extensions(f: &mut Fixture, extensions: &str) -> tempfile::TempDir {
    let dirs = tempfile::tempdir().expect("config");
    std::fs::write(dirs.path().join("extensions.toml"), extensions).expect("written");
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
    dirs
}

/// The safe retry learns from stored decisions: with decision records
/// off, a device's decisions are still stored for it, and the list stays
/// switched off.
#[foxden_test_database::test]
async fn learns_without_decision_records(pool: PgPool) {
    let mut f = common::fixture(pool).await;
    remux(&f, &f.heat, "truehd").await;
    let _dirs = with_extensions(&mut f, "DecisionRecords = false\n");
    let (session, direct) = decide(&f, &f.heat, "").await;
    assert!(direct, "the AC-3 track plays");
    let (_, direct) = decide(&f, &f.heat, "?enableDirectPlay=false").await;
    assert!(!direct, "the client's fallback");
    let limits = learned(&f).await;
    assert_eq!(limits.len(), 1, "{limits:?}");
    assert_eq!(limits[0]["PlaySessionId"], session.as_str());
    assert!(!decide(&f, &f.heat, "").await.1, "faithful from now on");
    assert_eq!(
        common::get(&f, "admin-token", "/foxden/Playback/Decisions")
            .await
            .0,
        StatusCode::NOT_FOUND,
        "no decision list"
    );
}

#[foxden_test_database::test]
async fn switched_off(pool: PgPool) {
    let mut f = common::fixture(pool).await;
    remux(&f, &f.heat, "truehd").await;
    f.database
        .learned_limits()
        .learn(
            "admin-dev",
            &[(
                "CompatibleAudioTrack".to_owned(),
                "mkv:truehd>ac3".to_owned(),
            )],
            "s",
        )
        .await
        .expect("learned");
    let _dirs = with_extensions(&mut f, "SafeRetry = false\n");
    assert!(
        decide(&f, &f.heat, "").await.1,
        "what was learned is ignored"
    );
    decide(&f, &f.heat, "?enableDirectPlay=false").await;
    assert_eq!(
        common::get(&f, "admin-token", LIMITS).await.0,
        StatusCode::NOT_FOUND
    );
    let stored = f
        .database
        .learned_limits()
        .list(None)
        .await
        .expect("listed");
    assert_eq!(stored.len(), 1, "nothing new learned");
}

async fn age(f: &Fixture, interval: &str) {
    sqlx::query("UPDATE playback_decisions SET decided_at = now() - $1::interval")
        .bind(interval)
        .execute(f.database.pool())
        .await
        .expect("aged");
}

#[foxden_test_database::test]
async fn old_decisions_are_not_blamed(pool: PgPool) {
    let f = common::fixture(pool).await;
    remux(&f, &f.heat, "truehd").await;
    decide(&f, &f.heat, "").await;
    age(&f, "31 minutes").await;
    decide(&f, &f.heat, "?enableDirectPlay=false").await;
    assert!(learned(&f).await.is_empty(), "the retry window has passed");
    let (session, _) = decide(&f, &f.heat, "").await;
    age(&f, "2 minutes").await;
    stop(&f, &f.heat, &session, 0, false).await;
    assert!(
        learned(&f).await.is_empty(),
        "an early stop long after the decision"
    );
    stop(&f, &f.heat, &session, 0, true).await;
    assert_eq!(learned(&f).await.len(), 1, "Failed counts at any age");
}

#[foxden_test_database::test]
async fn the_named_session_is_blamed(pool: PgPool) {
    let f = common::fixture(pool).await;
    remux(&f, &f.heat, "truehd").await;
    let (bolder, _) = decide(&f, &f.heat, "").await;
    let chosen = format!(
        "?mediaSourceId={}&audioStreamIndex=1",
        f.heat.id.as_uuid().simple()
    );
    let (faithful, _) = decide(&f, &f.heat, &chosen).await;
    stop(&f, &f.heat, &faithful, 0, true).await;
    assert!(
        learned(&f).await.is_empty(),
        "the failed session took no bolder layer"
    );
    stop(&f, &f.heat, &bolder, 0, true).await;
    assert_eq!(learned(&f).await.len(), 1, "the earlier session did");
}

#[foxden_test_database::test]
async fn direct_stream_off_is_a_retry_too(pool: PgPool) {
    let f = common::fixture(pool).await;
    remux(&f, &f.heat, "truehd").await;
    decide(&f, &f.heat, "").await;
    decide(&f, &f.heat, "?enableDirectStream=false").await;
    assert_eq!(learned(&f).await.len(), 1);
}
