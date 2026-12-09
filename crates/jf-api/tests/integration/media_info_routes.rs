//! `MediaInfoController` through the API router: playback info with and
//! without a device profile, live streams and the bitrate test.

use crate::common;

use std::net::IpAddr;

use axum::body;
use axum::body::Body;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use jf_api::ClientOrigin;
use jf_core::FileData;
use jf_core::ItemKind;
use jf_core::MediaAttachment;
use jf_core::MediaStream;
use jf_core::MediaStreamType;
use jf_core::MediaType;
use jf_db::ItemMedia;
use jf_model::generated::objects::PlaybackInfoResponse;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;
use tower::ServiceExt;

use common::Fixture;

fn stream(index: i32, kind: MediaStreamType, codec: &str) -> MediaStream {
    let mut stream = MediaStream::new(index, kind);
    stream.codec = Some(codec.to_owned());
    stream
}

/// Heat as a probed Matroska file: h264 1080p, AC-3 5.1 (default), AAC
/// stereo, an external SubRip file and a font.
async fn probed_heat(f: &Fixture) {
    let mut heat = f.heat.clone();
    heat.media_type = Some(MediaType::Video);
    heat.file = Some(FileData {
        container: Some("mkv".to_owned()),
        total_bitrate: Some(5_000_000),
        ..FileData::default()
    });
    f.database.items().save(&heat).await.expect("heat");
    let mut video = stream(0, MediaStreamType::Video, "h264");
    video.video.width = Some(1920);
    video.video.height = Some(1080);
    video.bit_rate = Some(4_000_000);
    let mut surround = stream(1, MediaStreamType::Audio, "ac3");
    surround.audio.channels = Some(6);
    surround.flags.is_default = true;
    let mut stereo = stream(2, MediaStreamType::Audio, "aac");
    stereo.audio.channels = Some(2);
    let mut subtitle = stream(3, MediaStreamType::Subtitle, "subrip");
    subtitle.is_external = true;
    subtitle.path = Some("/movies/Heat.en.srt".to_owned());
    let media = ItemMedia {
        item: heat.id,
        streams: vec![video, surround, stereo, subtitle],
        chapters: Vec::new(),
        attachments: vec![MediaAttachment {
            index: 4,
            file_name: Some("font.ttf".to_owned()),
            ..MediaAttachment::default()
        }],
    };
    f.database
        .items()
        .save_media(&[&media])
        .await
        .expect("media");
}

/// A browser-like profile: Matroska with h264 and AAC/AC-3 played
/// directly, HLS in MPEG-TS otherwise, WebVTT subtitles.
fn profile(direct_container: &str) -> Value {
    json!({
        "DirectPlayProfiles": [{
            "Container": direct_container, "Type": "Video", "VideoCodec": "h264", "AudioCodec": "aac,ac3"
        }],
        "TranscodingProfiles": [{
            "Container": "ts", "Type": "Video", "VideoCodec": "h264", "AudioCodec": "aac,ac3",
            "Protocol": "hls", "Context": "Streaming", "MaxAudioChannels": "2", "MinSegments": "1"
        }],
        "SubtitleProfiles": [{"Format": "vtt", "Method": "External"}]
    })
}

fn with_profile(direct_container: &str) -> Value {
    json!({"DeviceProfile": profile(direct_container)})
}

fn response(status: StatusCode, body: &str) -> Value {
    assert_eq!(status, StatusCode::OK, "{body}");
    serde_json::from_str::<PlaybackInfoResponse>(body).expect("the wire model");
    serde_json::from_str(body).expect("JSON")
}

/// The first source of a playback info answer.
async fn first_source(f: &Fixture, uri: &str, body: &Value) -> Value {
    let (status, body) = common::post(f, "admin-token", uri, body).await;
    response(status, &body)["MediaSources"][0].clone()
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn sources_without_a_profile(pool: PgPool) {
    let f = common::fixture(pool).await;
    probed_heat(&f).await;
    let uri = format!("/Items/{}/PlaybackInfo", f.heat.id);
    let (status, body) = common::get(&f, "admin-token", &uri).await;
    let info = response(status, &body);
    let session = info["PlaySessionId"].as_str().expect("a session");
    assert_eq!(session.len(), 32);
    let source = &info["MediaSources"][0];
    assert_eq!(source["SupportsDirectPlay"], true);
    assert!(source.get("TranscodingUrl").is_none());
    assert_eq!(source["MediaStreams"].as_array().map(Vec::len), Some(4));
    let source = first_source(&f, &uri, &json!({})).await;
    assert!(source.get("TranscodingUrl").is_none(), "no profile");
    let (status, body) = common::get(&f, "key-token", &uri).await;
    let source = &response(status, &body)["MediaSources"][0];
    assert_eq!(source["SupportsDirectPlay"], true, "API keys too");
    let unknown = format!("{uri}?mediaSourceId=abc");
    for token in ["admin-token", "key-token"] {
        let (status, body) = common::post(&f, token, &unknown, &with_profile("mkv")).await;
        let info = response(status, &body);
        assert_eq!(info["ErrorCode"], "NoCompatibleStream");
        assert_eq!(info["MediaSources"], json!([]));
        assert!(info.get("PlaySessionId").is_none());
    }
    let (status, _) = common::get(
        &f,
        "admin-token",
        &format!("/Items/{}/PlaybackInfo", f.movies.id),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "a folder has no sources");
    let (status, _) = common::get(&f, "erin-token", &uri).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "not in her libraries");
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn a_video_without_a_file(pool: PgPool) {
    let f = common::fixture(pool).await;
    let mut virtual_movie =
        common::item(ItemKind::Movie, "/movies/Ronin", "Ronin", Some(&f.movies));
    virtual_movie.path = None;
    virtual_movie.media_type = Some(MediaType::Video);
    common::save_under(&f, &virtual_movie, &f.movies).await;
    let uri = format!("/Items/{}/PlaybackInfo", virtual_movie.id);
    let (status, body) = common::get(&f, "admin-token", &uri).await;
    assert_eq!(response(status, &body)["ErrorCode"], "NoCompatibleStream");
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn direct_play(pool: PgPool) {
    let f = common::fixture(pool).await;
    probed_heat(&f).await;
    let uri = format!("/Items/{}/PlaybackInfo", f.heat.id);
    let source = first_source(&f, &uri, &with_profile("mkv,webm")).await;
    let id = f.heat.id.as_uuid();
    assert_eq!(source["SupportsDirectPlay"], true);
    assert_eq!(source["SupportsDirectStream"], true);
    assert_eq!(
        source["SupportsTranscoding"], true,
        "the profile can transcode"
    );
    assert!(source.get("TranscodingUrl").is_none());
    assert_eq!(source["DefaultAudioStreamIndex"], 1);
    let subtitle = &source["MediaStreams"][3];
    assert_eq!(subtitle["DeliveryMethod"], "External");
    let source_id = id.simple();
    assert_eq!(
        subtitle["DeliveryUrl"],
        format!(
            "/Videos/{}/{source_id}/Subtitles/3/0/Stream.vtt?ApiKey=admin-token",
            id.hyphenated()
        )
    );
    assert_eq!(subtitle["IsExternalUrl"], false);
    assert_eq!(
        source["MediaAttachments"][0]["DeliveryUrl"],
        format!("/Videos/{}/{source_id}/Attachments/4", id.hyphenated())
    );
    // The device's reported profile stands in for a missing one.
    let capabilities = json!({"DeviceProfile": profile("mp4")});
    let (status, _) = common::post(
        &f,
        "admin-token",
        "/Sessions/Capabilities/Full",
        &capabilities,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let source = first_source(&f, &uri, &json!({})).await;
    assert_eq!(source["SupportsDirectPlay"], false, "{source}");
    assert_eq!(source["TranscodingContainer"], "ts");
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn no_backend_no_transcoding(pool: PgPool) {
    // PLAN section 1: with no ffmpeg, a transcode only ffmpeg could do
    // (MP3 audio: no native encoder) is reported as one the source does
    // not support.
    let f = common::fixture_without_ffmpeg(pool).await;
    probed_heat(&f).await;
    let uri = format!("/Items/{}/PlaybackInfo", f.heat.id);
    let mut mp3 = with_profile("mp4");
    mp3["DeviceProfile"]["TranscodingProfiles"][0]["AudioCodec"] = json!("mp3");
    let (status, body) = common::post(&f, "admin-token", &uri, &mp3).await;
    let info = response(status, &body);
    let source = &info["MediaSources"][0];
    assert_eq!(source["SupportsDirectPlay"], false);
    assert_eq!(source["SupportsTranscoding"], false, "{source}");
    assert!(
        source
            .get("TranscodingUrl")
            .is_none_or(serde_json::Value::is_null),
        "{source}"
    );
    assert!(
        info.get("ErrorCode").is_none_or(serde_json::Value::is_null),
        "as Jellyfin: no error code"
    );
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn transcoding(pool: PgPool) {
    let f = common::fixture(pool).await;
    probed_heat(&f).await;
    let uri = format!("/Items/{}/PlaybackInfo", f.heat.id);
    let (status, body) = common::post(&f, "admin-token", &uri, &with_profile("mp4")).await;
    let info = response(status, &body);
    let source = &info["MediaSources"][0];
    assert_eq!(source["SupportsDirectPlay"], false);
    assert_eq!(source["SupportsDirectStream"], false);
    assert_eq!(source["TranscodingContainer"], "ts");
    assert_eq!(source["TranscodingSubProtocol"], "hls");
    assert_eq!(
        source["MediaStreams"][1]["Channels"], 2,
        "capped to the profile's channels"
    );
    let url = source["TranscodingUrl"].as_str().expect("a URL");
    let session = info["PlaySessionId"].as_str().expect("session");
    let prefix = format!("/videos/{}/master.m3u8?", f.heat.id.as_uuid().hyphenated());
    assert!(url.starts_with(&prefix), "{url}");
    for part in [
        "&VideoCodec=h264&AudioCodec=aac,ac3&AudioStreamIndex=1",
        &format!("&PlaySessionId={session}&ApiKey=admin-token"),
        "&TranscodeReasons=ContainerNotSupported,AudioChannelsNotSupported",
    ] {
        assert!(url.contains(part), "{part} in {url}");
    }
    let (status, _) = common::post(&f, "key-token", &uri, &with_profile("mkv")).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "a profile needs a user");
    let (status, _) = common::post(
        &f,
        "admin-token",
        &format!("{uri}?liveStreamId=x"),
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "no live streams");
    let (status, _) = common::post(
        &f,
        "admin-token",
        &format!("{uri}?liveStreamId=%20"),
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "a blank id is none");
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn request_switches(pool: PgPool) {
    let f = common::fixture(pool).await;
    probed_heat(&f).await;
    let uri = format!("/Items/{}/PlaybackInfo", f.heat.id);
    let source_id = f.heat.id.as_uuid().simple();
    let chosen = format!(
        "{uri}?enableDirectPlay=false&allowVideoStreamCopy=false&allowAudioStreamCopy=false\
         &startTimeTicks=600000000&mediaSourceId={source_id}&audioStreamIndex=2&subtitleStreamIndex=3"
    );
    let source = first_source(&f, &chosen, &with_profile("mkv")).await;
    assert_eq!(source["DefaultAudioStreamIndex"], 2);
    assert_eq!(source["DefaultSubtitleStreamIndex"], 3);
    let url = source["TranscodingUrl"].as_str().expect("transcoded");
    // HLS starts by segment, so no start time.
    assert!(
        url.contains("&AudioStreamIndex=2&") && !url.contains("StartTimeTicks"),
        "{url}"
    );
    assert!(
        url.ends_with("&allowVideoStreamCopy=false&allowAudioStreamCopy=false"),
        "{url}"
    );
    let off = format!("{uri}?mediaSourceId={source_id}&subtitleStreamIndex=-1");
    let source = first_source(&f, &off, &with_profile("mkv")).await;
    assert_eq!(source["DefaultSubtitleStreamIndex"], -1, "subtitles off");
    // The indexes only count for the source they name.
    let source = first_source(
        &f,
        &format!("{uri}?audioStreamIndex=2"),
        &with_profile("mkv"),
    )
    .await;
    assert_eq!(source["DefaultAudioStreamIndex"], 1, "no source named");
    let refused =
        format!("{uri}?enableDirectPlay=false&enableTranscoding=false&allowVideoStreamCopy=false");
    let source = first_source(&f, &refused, &with_profile("mkv")).await;
    assert_eq!(source["SupportsDirectPlay"], false);
    assert!(
        source.get("TranscodingContainer").is_none(),
        "nothing can transcode: {source}"
    );
    // A bitrate below the file's: the query's wins over the body's.
    let mut low = with_profile("mkv");
    low["MaxStreamingBitrate"] = json!(1_000_000);
    let source = first_source(&f, &uri, &low).await;
    let url = source["TranscodingUrl"].as_str().expect("over the limit");
    assert!(url.contains("ContainerBitrateExceedsLimit"), "{url}");
    let source = first_source(
        &f,
        &format!("{uri}?maxStreamingBitrate=1000000"),
        &with_profile("mkv"),
    )
    .await;
    assert_eq!(source["SupportsDirectPlay"], false, "the query's limit");
    let source = first_source(&f, &format!("{uri}?maxStreamingBitrate=90000000"), &low).await;
    assert_eq!(source["SupportsDirectPlay"], true, "the query wins");
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn user_limits(pool: PgPool) {
    let f = common::fixture(pool).await;
    probed_heat(&f).await;
    let uri = format!("/Items/{}/PlaybackInfo", f.heat.id);
    sqlx::query("UPDATE users SET remote_client_bitrate_limit = 1000000 WHERE username = 'admin'")
        .execute(f.database.pool())
        .await
        .expect("limit");
    let body = with_profile("mkv");
    let (_, _, lan) = request(&f, "POST", &uri, Some(&body), Some("192.168.1.20")).await;
    let lan: Value = serde_json::from_slice(&lan).expect("JSON");
    assert_eq!(lan["MediaSources"][0]["SupportsDirectPlay"], true);
    let (_, _, remote) = request(&f, "POST", &uri, Some(&body), Some("203.0.113.9")).await;
    let remote: Value = serde_json::from_slice(&remote).expect("JSON");
    assert_eq!(
        remote["MediaSources"][0]["SupportsDirectPlay"], false,
        "held to the limit"
    );
    sqlx::query(
        "UPDATE users SET enable_audio_playback_transcoding = false, enable_video_playback_transcoding = false,
                          enable_playback_remuxing = false
         WHERE username = 'admin'",
    )
    .execute(f.database.pool())
    .await
    .expect("rights");
    let source = first_source(&f, &uri, &with_profile("mp4")).await;
    assert_eq!(source["SupportsTranscoding"], false);
    assert!(source.get("TranscodingUrl").is_none(), "{source}");
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn audio(pool: PgPool) {
    let f = common::fixture(pool).await;
    let mut song = common::item(
        ItemKind::Audio,
        "/movies/song.flac",
        "Song",
        Some(&f.movies),
    );
    song.media_type = Some(MediaType::Audio);
    song.is_folder = false;
    song.file = Some(FileData {
        container: Some("flac".to_owned()),
        // Jellyfin assumes 40 Mbps for an unknown bitrate.
        total_bitrate: Some(900_000),
        ..FileData::default()
    });
    common::save_under(&f, &song, &f.movies).await;
    let mut track = stream(0, MediaStreamType::Audio, "flac");
    track.audio.channels = Some(2);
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
    let body = json!({"DeviceProfile": {
        "DirectPlayProfiles": [{"Container": "mp3", "Type": "Audio"}],
        "TranscodingProfiles": [{
            "Container": "mp3", "Type": "Audio", "AudioCodec": "mp3", "Protocol": "http", "Context": "Streaming"
        }]
    }});
    let uri = format!("/Items/{}/PlaybackInfo", song.id);
    let started = format!("{uri}?startTimeTicks=600000000");
    let source = first_source(&f, &started, &body).await;
    assert_eq!(source["SupportsTranscoding"], true);
    let url = source["TranscodingUrl"].as_str().expect("transcoded");
    assert!(url.contains("&StartTimeTicks=600000000&"), "{url}");
    // Nothing allowed: no decision, so only the switches show.
    let refused =
        format!("{uri}?enableDirectPlay=false&enableDirectStream=false&enableTranscoding=false");
    let source = first_source(&f, &refused, &body).await;
    for flag in [
        "SupportsDirectPlay",
        "SupportsDirectStream",
        "SupportsTranscoding",
    ] {
        assert_eq!(source[flag], false, "{flag}");
    }
    let mut flac = body.clone();
    flac["DeviceProfile"]["DirectPlayProfiles"][0]["Container"] = json!("flac");
    sqlx::query(
        "UPDATE users SET enable_audio_playback_transcoding = false WHERE username = 'admin'",
    )
    .execute(f.database.pool())
    .await
    .expect("rights");
    let source = first_source(&f, &uri, &body).await;
    assert_eq!(source["SupportsTranscoding"], false);
    assert!(source.get("TranscodingUrl").is_none(), "{source}");
    let source = first_source(&f, &uri, &flac).await;
    assert_eq!(source["SupportsDirectPlay"], true);
    assert_eq!(source["SupportsTranscoding"], false, "the user may not");
}

/// A request as `admin`, from `from` when given; the status, content type
/// and body bytes.
async fn request(
    f: &Fixture,
    method: &str,
    uri: &str,
    json: Option<&Value>,
    from: Option<&str>,
) -> (StatusCode, Option<String>, Vec<u8>) {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::AUTHORIZATION, "MediaBrowser Token=\"admin-token\"");
    let body = match json {
        Some(json) => {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            Body::from(json.to_string())
        }
        None => Body::empty(),
    };
    let mut request = builder.body(body).expect("request");
    if let Some(from) = from {
        let mut origin = ClientOrigin::unknown();
        origin.remote_ip = from.parse::<IpAddr>().expect("an address");
        request.extensions_mut().insert(origin);
    }
    let response = f.app.clone().oneshot(request).await.expect("infallible");
    let status = response.status();
    let kind = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let bytes = body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    (status, kind, bytes.to_vec())
}

async fn raw(f: &Fixture, method: &str, uri: &str) -> (StatusCode, Option<String>, Vec<u8>) {
    request(f, method, uri, None, None).await
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn live_streams_and_bitrate_test(pool: PgPool) {
    let f = common::fixture(pool).await;
    let (status, kind, bytes) = raw(&f, "GET", "/Playback/BitrateTest").await;
    assert_eq!(
        (status, kind.as_deref(), bytes.len()),
        (StatusCode::OK, Some("application/octet-stream"), 102_400)
    );
    let (_, _, bytes) = raw(&f, "GET", "/Playback/BitrateTest?size=10").await;
    assert_eq!(bytes.len(), 10);
    for size in ["0", "100000001", "x"] {
        let (status, _, _) = raw(&f, "GET", &format!("/Playback/BitrateTest?size={size}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "size {size}");
    }
    assert_eq!(
        raw(&f, "POST", "/LiveStreams/Open").await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        raw(&f, "POST", "/LiveStreams/Open?openToken=abc").await.0,
        StatusCode::NOT_FOUND
    );
    let body = json!({"OpenToken": "abc"});
    let (status, _, _) = request(&f, "POST", "/LiveStreams/Open", Some(&body), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "the body's token");
    assert_eq!(
        raw(&f, "POST", "/LiveStreams/Close").await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        raw(&f, "POST", "/LiveStreams/Close?liveStreamId=abc")
            .await
            .0,
        StatusCode::NO_CONTENT
    );
}
