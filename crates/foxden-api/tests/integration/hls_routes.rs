//! `GET/HEAD /Videos/{itemId}/master.m3u8` through the API router: the
//! master playlist of a remux, and the answers to requests it refuses.

use crate::common;

use axum::body;
use axum::body::Body;
use axum::http::HeaderMap;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use foxden_core::FileData;
use foxden_core::MediaStream;
use foxden_core::MediaStreamType;
use foxden_core::MediaType;
use foxden_db::ItemMedia;
use sqlx::PgPool;
use tower::ServiceExt;

use common::Fixture;

struct Answer {
    status: StatusCode,
    headers: HeaderMap,
    body: String,
}

async fn call(f: &Fixture, method: &str, uri: &str, token: Option<&str>) -> Answer {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        builder = builder.header(
            header::AUTHORIZATION,
            format!("MediaBrowser Token=\"{token}\""),
        );
    }
    let request = builder.body(Body::empty()).expect("request");
    let response = f.app.clone().oneshot(request).await.expect("infallible");
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    Answer {
        status,
        headers,
        body: String::from_utf8(bytes.to_vec()).expect("UTF-8"),
    }
}

/// Heat as HEVC Main 4.0 with AAC and an English SubRip track.
async fn hevc_heat(f: &Fixture) {
    let mut heat = f.heat.clone();
    heat.media_type = Some(MediaType::Video);
    heat.run_time_ticks = Some(72_000_000_000);
    heat.file = Some(FileData {
        container: Some("mkv".to_owned()),
        ..FileData::default()
    });
    f.database.items().save(&heat).await.expect("heat");
    let mut video = MediaStream::new(0, MediaStreamType::Video);
    video.codec = Some("hevc".to_owned());
    video.profile = Some("Main".to_owned());
    video.level = Some(120.0);
    video.bit_rate = Some(6_000_000);
    video.video.width = Some(1920);
    video.video.height = Some(1080);
    video.video.average_frame_rate = Some(23.976);
    let mut audio = MediaStream::new(1, MediaStreamType::Audio);
    audio.codec = Some("aac".to_owned());
    audio.audio.channels = Some(2);
    audio.bit_rate = Some(192_000);
    audio.flags.is_default = true;
    let mut subtitle = MediaStream::new(2, MediaStreamType::Subtitle);
    subtitle.codec = Some("subrip".to_owned());
    subtitle.language = Some("eng".to_owned());
    let media = ItemMedia {
        item: heat.id,
        streams: vec![video, audio, subtitle],
        chapters: Vec::new(),
        attachments: Vec::new(),
    };
    f.database
        .items()
        .save_media(&[&media])
        .await
        .expect("media");
}

fn master(f: &Fixture, query: &str) -> String {
    let source = f.heat.id.as_uuid().simple();
    format!(
        "/Videos/{}/master.m3u8?MediaSourceId={source}{query}",
        f.heat.id
    )
}

#[foxden_test_database::test]
async fn a_remux_gets_its_master_playlist(pool: PgPool) {
    let f = common::fixture(pool).await;
    hevc_heat(&f).await;
    let source = f.heat.id.as_uuid().simple();
    let query = "&VideoCodec=hevc,h264&AudioCodec=aac,mp3&SegmentContainer=mp4";
    let answer = call(&f, "GET", &master(&f, query), Some("admin-token")).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    let content_type = answer.headers.get(header::CONTENT_TYPE).expect("type");
    assert_eq!(
        content_type, "application/vnd.apple.mpegurl",
        "playlist type"
    );
    assert_eq!(answer.headers.get(header::EXPIRES).expect("expires"), "0");
    let mut lines = answer.body.lines();
    assert_eq!(lines.next(), Some("#EXTM3U"));
    let entry = lines.next().expect("entry");
    assert!(entry.starts_with("#EXT-X-STREAM-INF:BANDWIDTH="), "{entry}");
    assert!(
        entry.ends_with(
            ",VIDEO-RANGE=SDR,CODECS=\"hvc1.1.4.L120.B0,mp4a.40.2\",RESOLUTION=1920x1080,\
             FRAME-RATE=23.976"
        ),
        "{entry}"
    );
    let expected_url = format!(
        "main.m3u8?MediaSourceId={source}&VideoCodec=hevc,h264&AudioCodec=copy&SegmentContainer=mp4"
    );
    assert_eq!(lines.next(), Some(expected_url.as_str()));
    assert_eq!(lines.next(), None);
    let head = call(&f, "HEAD", &master(&f, query), Some("admin-token")).await;
    assert_eq!((head.status, head.body.as_str()), (StatusCode::OK, ""));
    assert_eq!(head.headers.get(header::EXPIRES).expect("expires"), "0");
}

#[foxden_test_database::test]
async fn hls_subtitles_join_the_manifest(pool: PgPool) {
    let f = common::fixture(pool).await;
    hevc_heat(&f).await;
    let source = f.heat.id.as_uuid().simple();
    let query = "&VideoCodec=hevc&AudioCodec=aac&SubtitleMethod=Hls&SubtitleStreamIndex=2";
    let answer = call(&f, "GET", &master(&f, query), Some("admin-token")).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    let expected = format!(
        "#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"subs\",NAME=\"English - SUBRIP\",DEFAULT=YES,\
         FORCED=NO,AUTOSELECT=YES,URI=\"{source}/Subtitles/2/subtitles.m3u8?SegmentLength=30\
         &ApiKey=admin-token\",LANGUAGE=\"eng\""
    );
    assert_eq!(answer.body.lines().nth(1), Some(expected.as_str()));
    assert!(
        answer.body.contains(",SUBTITLES=\"subs\"\n"),
        "{}",
        answer.body
    );
}

#[foxden_test_database::test]
async fn refused_requests(pool: PgPool) {
    let f = common::fixture(pool).await;
    hevc_heat(&f).await;
    let id = f.heat.id;
    let cases = [
        (None, master(&f, ""), StatusCode::UNAUTHORIZED),
        (
            Some("admin-token"),
            format!("/Videos/{id}/master.m3u8?VideoCodec=hevc"),
            StatusCode::BAD_REQUEST,
        ),
        (
            Some("admin-token"),
            master(&f, "&level=4.x"),
            StatusCode::BAD_REQUEST,
        ),
        (
            Some("admin-token"),
            master(&f, "&maxWidth=wide"),
            StatusCode::BAD_REQUEST,
        ),
        (
            Some("admin-token"),
            master(&f, "&AudioCodec=a/b"),
            StatusCode::BAD_REQUEST,
        ),
        (
            Some("admin-token"),
            format!("/Videos/{id}/master.m3u8?MediaSourceId=other"),
            StatusCode::NOT_FOUND,
        ),
        (
            Some("admin-token"),
            master(&f, "&VideoCodec=hevc&AudioCodec=mp3"),
            StatusCode::OK,
        ),
        (
            Some("admin-token"),
            master(&f, "&VideoCodec=h264&AudioCodec=aac"),
            StatusCode::OK,
        ),
        (
            Some("admin-token"),
            master(&f, "&VideoCodec=hevc&AudioCodec=aac&Params=;;;;;;x"),
            // A number that does not parse (`int.Parse` throws).
            StatusCode::INTERNAL_SERVER_ERROR,
        ),
    ];
    // Transcodes get their playlists from the ffmpeg backend.
    for (token, uri, status) in cases {
        let answer = call(&f, "GET", &uri, token).await;
        assert_eq!(answer.status, status, "{uri}: {}", answer.body);
    }
}

#[foxden_test_database::test]
async fn allowing_hevc_encoding_lets_transcodes_choose_it(pool: PgPool) {
    let f = common::fixture(pool).await;
    hevc_heat(&f).await;
    let query =
        "&VideoCodec=hevc,h264&AudioCodec=aac&AllowVideoStreamCopy=false&SegmentContainer=mp4";
    let codecs = |body: &str| {
        let entry = body.lines().nth(1).unwrap_or_default().to_owned();
        let start = entry.find("CODECS=\"").map_or(0, |at| at + 8);
        entry[start..].chars().take(4).collect::<String>()
    };
    let answer = call(&f, "GET", &master(&f, query), Some("admin-token")).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    assert_eq!(
        codecs(&answer.body),
        "avc1",
        "HEVC last by default: {}",
        answer.body
    );

    let allow = serde_json::json!({"AllowHevcEncoding": true});
    let (status, body) =
        common::post(&f, "admin-token", "/System/Configuration/encoding", &allow).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let answer = call(&f, "GET", &master(&f, query), Some("admin-token")).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    assert_eq!(codecs(&answer.body), "hvc1", "allowed: {}", answer.body);
}

#[foxden_test_database::test]
async fn transcodes_need_ffmpeg(pool: PgPool) {
    let f = common::fixture_without_ffmpeg(pool).await;
    hevc_heat(&f).await;
    let answer = call(
        &f,
        "GET",
        &master(&f, "&VideoCodec=h264&AudioCodec=aac"),
        Some("admin-token"),
    )
    .await;
    assert_eq!(
        answer.status,
        StatusCode::INTERNAL_SERVER_ERROR,
        "no backend: {}",
        answer.body
    );
}

#[foxden_test_database::test]
async fn routes_without_a_remux(pool: PgPool) {
    let f = common::fixture(pool).await;
    hevc_heat(&f).await;
    let id = f.heat.id;
    let token = Some("admin-token");
    let cases = [
        (
            "GET",
            format!("/Videos/{id}/live.m3u8?VideoCodec=hevc&AudioCodec=aac"),
            token,
            StatusCode::INTERNAL_SERVER_ERROR,
        ),
        (
            "GET",
            format!("/Videos/{id}/live.m3u8?container=a/b"),
            token,
            StatusCode::BAD_REQUEST,
        ),
        (
            "GET",
            format!("/Videos/{id}/live.m3u8"),
            None,
            StatusCode::UNAUTHORIZED,
        ),
        (
            "GET",
            format!("/Videos/{id}/hls/p/stream.m3u8"),
            token,
            StatusCode::BAD_REQUEST,
        ),
        (
            "GET",
            format!("/Videos/{id}/hls/p/3.ts"),
            token,
            StatusCode::NOT_FOUND,
        ),
        (
            "GET",
            format!("/Videos/{id}/hls/p/3.ts"),
            None,
            StatusCode::UNAUTHORIZED,
        ),
        (
            "GET",
            format!("/Audio/{id}/hls/3/stream.mp3"),
            token,
            StatusCode::NOT_FOUND,
        ),
        (
            "GET",
            format!("/Audio/{id}/hls/3/stream.aac"),
            token,
            StatusCode::NOT_FOUND,
        ),
        (
            "DELETE",
            "/Videos/ActiveEncodings?deviceId=d&playSessionId=p".to_owned(),
            token,
            StatusCode::NO_CONTENT,
        ),
        (
            "DELETE",
            "/Videos/ActiveEncodings?deviceId=d".to_owned(),
            token,
            StatusCode::BAD_REQUEST,
        ),
        (
            "DELETE",
            "/Videos/ActiveEncodings?deviceId=d&playSessionId=p".to_owned(),
            None,
            StatusCode::UNAUTHORIZED,
        ),
        (
            "DELETE",
            "/Videos/ActiveEncodings?deviceId=d&playSessionId=p".to_owned(),
            Some("erin-token"),
            StatusCode::FORBIDDEN,
        ),
        (
            "DELETE",
            "/Videos/ActiveEncodings?deviceId=ERIN-DEV&playSessionId=p".to_owned(),
            Some("erin-token"),
            StatusCode::NO_CONTENT,
        ),
    ];
    for (method, uri, token, status) in cases {
        let answer = call(&f, method, &uri, token).await;
        assert_eq!(answer.status, status, "{method} {uri}: {}", answer.body);
    }
    let legacy = call(&f, "GET", &format!("/Videos/{id}/hls/p/stream.m3u8"), token).await;
    assert_eq!(
        legacy.body, "\"Invalid segment.\"",
        "Jellyfin's text, as JSON by default"
    );
}

/// A playback's requests after the first reuse the item and source it
/// loaded (`HlsSources`): the same answer from fewer statements.
#[foxden_test_database::test]
async fn later_requests_reuse_the_loaded_source(pool: PgPool) {
    let f = common::fixture(pool).await;
    hevc_heat(&f).await;
    let query = "&VideoCodec=hevc,h264&AudioCodec=aac,mp3&SegmentContainer=mp4";
    let uri = master(&f, query);
    let (first, first_count) =
        common::query_counter::count_queries(call(&f, "GET", &uri, Some("admin-token"))).await;
    let (again, again_count) =
        common::query_counter::count_queries(call(&f, "GET", &uri, Some("admin-token"))).await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.body);
    assert_eq!(again.body, first.body, "the same playlist");
    assert!(
        again_count < first_count,
        "{again_count} statements again, {first_count} the first time"
    );
}

/// Losing access ends a playback's next request at once, though its
/// source was loaded a moment before (`HlsSources` emptied on the change).
#[foxden_test_database::test]
async fn losing_access_ends_the_next_request(pool: PgPool) {
    let f = common::fixture(pool).await;
    hevc_heat(&f).await;
    let erin = f.users[1];
    let (status, user) = common::get(&f, "admin-token", &format!("/Users/{erin}")).await;
    assert_eq!(status, StatusCode::OK);
    let user: serde_json::Value = serde_json::from_str(&user).expect("JSON");
    let set_all_folders = |all: bool| {
        let mut policy = user["Policy"].clone();
        policy["EnableAllFolders"] = serde_json::Value::Bool(all);
        policy
    };
    let uri = format!("/Users/{erin}/Policy");
    let (status, text) = common::post(&f, "admin-token", &uri, &set_all_folders(true)).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{text}");
    let query = "&VideoCodec=hevc,h264&AudioCodec=aac,mp3&SegmentContainer=mp4";
    let playing = call(&f, "GET", &master(&f, query), Some("erin-token")).await;
    assert_eq!(playing.status, StatusCode::OK, "{}", playing.body);
    let again = call(&f, "GET", &master(&f, query), Some("erin-token")).await;
    assert_eq!(again.status, StatusCode::OK, "kept a moment");

    let (status, text) = common::post(&f, "admin-token", &uri, &set_all_folders(false)).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{text}");
    let refused = call(&f, "GET", &master(&f, query), Some("erin-token")).await;
    assert_eq!(
        refused.status,
        StatusCode::NOT_FOUND,
        "the movie is out of reach at once: {}",
        refused.body
    );
}
