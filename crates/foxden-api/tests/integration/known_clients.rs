//! ADR 0073: a known client's limits over its profile. The Samsung TV app
//! claims FLAC but stalls on it; its FLAC songs are converted to Ogg Opus
//! at 192 kbit/s (real jellyfin-ffmpeg; skipped when it is not installed).

use crate::common;
use crate::universal_transcodes;

use axum::body;
use axum::body::Body;
use axum::http::Method;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use common::Fixture;
use foxden_core::FileData;
use foxden_core::ItemKind;
use foxden_core::MediaStream;
use foxden_core::MediaStreamType;
use foxden_core::MediaType;
use foxden_db::ItemMedia;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;
use tower::ServiceExt;

/// The authorization the Samsung TV app sends, with the fixture's token.
const TIZEN: &str = "MediaBrowser Client=\"Jellyfin for Tizen\", Device=\"Samsung Smart TV\", \
                     DeviceId=\"tv\", Version=\"1.1.0\", Token=\"admin-token\"";
const WEB: &str = "MediaBrowser Client=\"Jellyfin Web\", Device=\"Firefox\", \
                   DeviceId=\"browser\", Version=\"10.11.11\", Token=\"admin-token\"";

/// The audio parts of the profile jellyfin-web builds on a Samsung TV.
fn tizen_profile() -> Value {
    json!({"DeviceProfile": {
        "DirectPlayProfiles": [
            {"Container": "flac", "Type": "Audio"},
            {"Container": "mp4", "AudioCodec": "flac", "Type": "Audio"},
            {"Container": "ogg", "AudioCodec": "opus", "Type": "Audio"},
            {"Container": "mp3", "Type": "Audio"}
        ],
        "TranscodingProfiles": [{
            "Container": "ts", "Type": "Audio", "AudioCodec": "aac",
            "Context": "Streaming", "Protocol": "hls", "MaxAudioChannels": "2"
        }]
    }})
}

async fn send(
    f: &Fixture,
    method: Method,
    uri: &str,
    auth: &str,
    body: Body,
) -> (StatusCode, Vec<u8>) {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::AUTHORIZATION, auth)
        .header(header::CONTENT_TYPE, "application/json")
        .body(body)
        .expect("request");
    let response = f.app.clone().oneshot(request).await.expect("infallible");
    let status = response.status();
    let bytes = body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    (status, bytes.to_vec())
}

/// The song's first source as `PlaybackInfo` decides it for `auth`.
async fn first_source(f: &Fixture, song: &str, auth: &str) -> Value {
    let uri = format!("/Items/{song}/PlaybackInfo");
    let body = Body::from(tizen_profile().to_string());
    let (status, bytes) = send(f, Method::POST, &uri, auth, body).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&bytes)
    );
    let info: Value = serde_json::from_slice(&bytes).expect("json");
    info["MediaSources"][0].clone()
}

#[foxden_test_database::test]
async fn samsung_tvs_get_flac_as_opus(pool: PgPool) {
    let Some(f) = common::fixture_with_real_ffmpeg(pool).await else {
        return;
    };
    let temp = tempfile::tempdir().expect("temp dir");
    let song = universal_transcodes::flac_song(&f, temp.path()).await;
    let song = song.id.as_uuid().simple().to_string();

    let web = first_source(&f, &song, WEB).await;
    assert_eq!(web["SupportsDirectPlay"], true, "{web}");

    let tv = first_source(&f, &song, TIZEN).await;
    assert_eq!(tv["SupportsDirectPlay"], false, "{tv}");
    assert_eq!(tv["TranscodingSubProtocol"], "http", "{tv}");
    assert_eq!(tv["TranscodingContainer"], "ogg", "{tv}");
    let url = tv["TranscodingUrl"].as_str().expect("a transcoding URL");
    for part in ["AudioCodec=opus", "AudioBitrate=192000"] {
        assert!(url.contains(part), "{part} in {url}");
    }
    // Jellyfin's URLs start `/audio/`: foxden-server's request rewrite
    // matches paths in any case, which this router alone does not.
    let (path, query) = url.split_once('?').expect("a query");
    let path = foxden_api::api_route_paths()
        .canonicalize(path)
        .expect("a route");
    let url = format!("{path}?{query}");
    let (status, bytes) = send(&f, Method::GET, &url, TIZEN, Body::empty()).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "{url}: {}",
        String::from_utf8_lossy(&bytes)
    );
    assert!(bytes.starts_with(b"OggS"), "an Ogg stream");
    assert_eq!(
        universal_transcodes::probe(&bytes, temp.path(), "out.ogg"),
        "opus,2"
    );
}

/// ADR 0073: the layer applies first in a decision, so an administrator's
/// direct play entry for the device (a TV that does play FLAC) is not
/// taken away by it.
#[foxden_test_database::test]
async fn an_administrators_entry_for_the_device_stands(pool: PgPool) {
    let f = common::fixture(pool).await;
    let mut song = common::item(
        ItemKind::Audio,
        "/data/movies/song.flac",
        "Song",
        Some(&f.movies),
    );
    song.media_type = Some(MediaType::Audio);
    song.is_folder = false;
    song.run_time_ticks = Some(200_000_000);
    song.file = Some(FileData {
        container: Some("flac".to_owned()),
        total_bitrate: Some(900_000),
        ..FileData::default()
    });
    common::save_under(&f, &song, &f.movies).await;
    let mut audio = MediaStream::new(0, MediaStreamType::Audio);
    audio.codec = Some("flac".to_owned());
    audio.audio.channels = Some(2);
    let media = ItemMedia {
        item: song.id,
        streams: vec![audio],
        chapters: Vec::new(),
        attachments: Vec::new(),
    };
    f.database
        .items()
        .save_media(&[&media])
        .await
        .expect("media");
    let song = song.id.as_uuid().simple().to_string();

    let tv = first_source(&f, &song, TIZEN).await;
    assert_eq!(tv["SupportsDirectPlay"], false, "the layer: {tv}");
    let settings =
        json!({"DeviceId": "admin-dev", "DirectPlay": [{"Container": "flac", "Type": "Audio"}]});
    let (status, bytes) = send(
        &f,
        Method::POST,
        "/foxden/Playback/DeviceOverrides",
        TIZEN,
        Body::from(settings.to_string()),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NO_CONTENT,
        "{}",
        String::from_utf8_lossy(&bytes)
    );
    let tv = first_source(&f, &song, TIZEN).await;
    assert_eq!(
        tv["SupportsDirectPlay"], true,
        "the administrator's entry: {tv}"
    );
}
