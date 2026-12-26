//! `SubtitleController`'s stream routes on a real Matroska clip
//! (`testdata/media/ass_vtt_subs.mkv`: an ASS track at index 1, a WebVTT
//! one at 2): the cache is filled on the first request and the answers
//! match jellyfin-ffmpeg's extraction (`<clip>.<index>.<ext>`) or
//! Jellyfin's writers.

use crate::common;

use std::path::PathBuf;

use axum::body;
use axum::body::Body;
use axum::http::HeaderMap;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use foxden_core::FileData;
use foxden_core::MediaType;
use foxden_db::ItemMedia;
use foxden_media::subtitles::subtitle_extraction;
use foxden_probe::ProbedFile;
use foxden_probe::ProbedItem;
use sqlx::PgPool;
use tower::ServiceExt;

use common::Fixture;

const CLIP: &str = "ass_vtt_subs.mkv";

struct Answer {
    status: StatusCode,
    headers: HeaderMap,
    body: Vec<u8>,
}

impl Answer {
    fn text(&self) -> String {
        String::from_utf8(self.body.clone()).expect("UTF-8")
    }

    fn content_type(&self) -> &str {
        self.headers
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
    }
}

async fn get(f: &Fixture, uri: &str, token: Option<&str>) -> Answer {
    let mut request = Request::builder().uri(uri);
    if let Some(token) = token {
        request = request.header(
            header::AUTHORIZATION,
            format!("MediaBrowser Token=\"{token}\""),
        );
    }
    let request = request.body(Body::empty()).expect("request");
    let response = f.app.clone().oneshot(request).await.expect("infallible");
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    Answer {
        status,
        headers,
        body: bytes.to_vec(),
    }
}

fn media(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata/media")
        .join(name)
}

/// Heat as the clip, probed and stored as a scan stores it.
async fn clip_heat(f: &Fixture) {
    heat_as(f, CLIP).await;
}

/// Heat as the fixture `name`.
async fn heat_as(f: &Fixture, name: &str) {
    let path = media(name);
    let probe = foxden_probe::probe_file(&path).expect("probe");
    let file = ProbedFile {
        item: ProbedItem::Video,
        video_type: None,
        path: &path,
    };
    let info = foxden_probe::media_info(&probe, &file);
    let mut heat = f.heat.clone();
    heat.media_type = Some(MediaType::Video);
    heat.path = Some(path.to_string_lossy().into_owned());
    heat.run_time_ticks = info.run_time_ticks;
    heat.file = Some(FileData {
        container: info.container.clone(),
        size: info.size,
        ..FileData::default()
    });
    f.database.items().save(&heat).await.expect("heat");
    let media = ItemMedia {
        item: heat.id,
        streams: info.streams,
        chapters: Vec::new(),
        attachments: Vec::new(),
    };
    f.database
        .items()
        .save_media(&[&media])
        .await
        .expect("media");
}

/// `/Videos/{heat}/{heat source}/Subtitles/{rest}`.
fn subtitles(f: &Fixture, rest: &str) -> String {
    let id = f.heat.id.as_uuid();
    format!("/Videos/{id}/{}/Subtitles/{rest}", id.simple())
}

#[foxden_test_database::test]
async fn embedded_tracks_from_the_cache(pool: PgPool) {
    let f = common::fixture(pool).await;
    clip_heat(&f).await;

    let srt = get(&f, &subtitles(&f, "2/Stream.srt"), None).await;
    assert_eq!(srt.status, StatusCode::OK, "anonymous, as in Jellyfin");
    assert_eq!(srt.content_type(), "application/x-subrip");
    let oracle = std::fs::read(media("ass_vtt_subs.2.srt")).expect("oracle");
    assert_eq!(
        srt.body, oracle,
        "the converted WebVTT track as it is cached"
    );

    let ass = get(&f, &subtitles(&f, "1/Stream.ass"), Some("admin-token")).await;
    let oracle = std::fs::read(media("ass_vtt_subs.1.ass")).expect("oracle");
    assert_eq!(ass.status, StatusCode::OK);
    assert_eq!(
        ass.body,
        subtitle_extraction::with_ass_font(oracle),
        "ASS copy"
    );

    let vtt = get(&f, &subtitles(&f, "2/0/Stream.vtt"), None).await;
    assert_eq!(vtt.content_type(), "text/vtt");
    let text = vtt.text();
    assert!(
        text.starts_with("\u{FEFF}WEBVTT") && text.contains("00:00:00.250 --> 00:00:00.900"),
        "written by Jellyfin's VttWriter: {text:?}"
    );

    let json = get(&f, &subtitles(&f, "2/Stream.js"), None).await;
    assert_eq!(json.content_type(), "application/json");
    assert!(
        json.text().contains("TrackEvents"),
        "js is json: {}",
        json.text()
    );

    let segment = get(
        &f,
        &format!(
            "{}?CopyTimestamps=true&AddVttTimeMap=true&StartPositionTicks=9000000",
            subtitles(&f, "2/Stream.vtt")
        ),
        None,
    )
    .await;
    let text = segment.text();
    assert!(
        text.starts_with("WEBVTT\nX-TIMESTAMP-MAP=MPEGTS:900000,LOCAL:00:00:00.000\n")
            && text.contains("00:00:01.000 --> 00:00:01.600")
            && !text.contains("00:00:00.250"),
        "the time map, events from the start on at their own times: {text:?}"
    );
}

#[foxden_test_database::test]
async fn sidecars_shift_the_stream_numbers(pool: PgPool) {
    let f = common::fixture(pool).await;
    clip_heat(&f).await;
    // A sidecar numbered 0, the file's own streams after it.
    let mut streams = f
        .database
        .items()
        .media_of(&[f.heat.id])
        .await
        .expect("media");
    let mut streams = streams.remove(&f.heat.id).expect("heat's streams").streams;
    for stream in &mut streams {
        stream.index += 1;
    }
    let mut sidecar = foxden_core::MediaStream::new(0, foxden_core::MediaStreamType::Subtitle);
    sidecar.codec = Some("subrip".to_owned());
    sidecar.path = Some("/media/heat.en.srt".to_owned());
    sidecar.is_external = true;
    streams.insert(0, sidecar);
    let shifted = ItemMedia {
        item: f.heat.id,
        streams,
        chapters: Vec::new(),
        attachments: Vec::new(),
    };
    f.database
        .items()
        .save_media(&[&shifted])
        .await
        .expect("media");

    let srt = get(&f, &subtitles(&f, "3/Stream.srt"), None).await;
    assert_eq!(srt.status, StatusCode::OK);
    let oracle = std::fs::read(media("ass_vtt_subs.2.srt")).expect("oracle");
    assert_eq!(srt.body, oracle, "stream 3 is the file's stream 2");
}

/// Heat's streams with `sidecars` (paths) numbered before the file's own,
/// as a scan stores them.
async fn add_sidecars(f: &Fixture, sidecars: &[PathBuf]) {
    let mut streams = Vec::new();
    for path in sidecars {
        let probe = foxden_probe::probe_sidecar(path).expect("sidecar probes");
        let file = ProbedFile {
            item: ProbedItem::Video,
            video_type: None,
            path,
        };
        for mut stream in foxden_probe::media_info(&probe, &file).streams {
            stream.index = i32::try_from(streams.len()).expect("few");
            stream.path = Some(path.to_string_lossy().into_owned());
            stream.is_external = true;
            streams.push(stream);
        }
    }
    let mut own = f
        .database
        .items()
        .media_of(&[f.heat.id])
        .await
        .expect("media");
    let own = own.remove(&f.heat.id).expect("heat's streams").streams;
    let start = i32::try_from(streams.len()).expect("few");
    for mut stream in own {
        stream.index += start;
        streams.push(stream);
    }
    let sidecar_media = ItemMedia {
        item: f.heat.id,
        streams,
        chapters: Vec::new(),
        attachments: Vec::new(),
    };
    f.database
        .items()
        .save_media(&[&sidecar_media])
        .await
        .expect("media");
}

fn sidecar(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata/subtitles/sidecars")
        .join(name)
}

#[foxden_test_database::test]
async fn sidecar_files(pool: PgPool) {
    let f = common::fixture(pool).await;
    clip_heat(&f).await;
    let pgs = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("subtitle_routes.sup");
    std::fs::write(&pgs, b"PG\x00\x00\x00\x00\x00\x00\x00\x00\x16\x00\x00").expect("write");
    // 0 UTF-16 SRT, 1 MicroDVD, 2 PGS, 3-4 the .mks (ASS, WebVTT); the
    // file's own streams from 5 (video, ASS, WebVTT).
    let files = [
        sidecar("movie.de.srt"),
        sidecar("movie.sub"),
        pgs.clone(),
        sidecar("movie.mks"),
    ];
    add_sidecars(&f, &files).await;

    let srt = get(&f, &subtitles(&f, "0/Stream.srt"), None).await;
    assert_eq!(srt.status, StatusCode::OK);
    assert_eq!(
        srt.text(),
        "1\r\n00:00:01,000 --> 00:00:02,000\r\nHallo\r\n",
        "UTF-16 re-encoded to UTF-8, mark dropped"
    );
    let vtt = get(&f, &subtitles(&f, "0/Stream.vtt"), None).await;
    assert!(vtt.text().contains("Hallo"), "converted: {}", vtt.text());

    let microdvd = get(&f, &subtitles(&f, "1/Stream.srt"), None).await;
    assert_eq!(
        microdvd.status,
        StatusCode::INTERNAL_SERVER_ERROR,
        "MicroDVD needs ffmpeg"
    );

    let raw = get(&f, &subtitles(&f, "2/Stream.pgssub"), None).await;
    assert_eq!(raw.status, StatusCode::OK);
    assert_eq!(raw.body, std::fs::read(&pgs).expect("pgs"), "PGS as it is");

    let mks = get(&f, &subtitles(&f, "4/Stream.srt"), None).await;
    assert_eq!(mks.status, StatusCode::OK);
    let oracle = std::fs::read(media("ass_vtt_subs.2.srt")).expect("oracle");
    assert_eq!(
        mks.text(),
        String::from_utf8(oracle).expect("UTF-8"),
        "the .mks WebVTT track"
    );
    let embedded = get(&f, &subtitles(&f, "7/Stream.srt"), None).await;
    assert_eq!(
        embedded.text(),
        mks.text(),
        "the video's own WebVTT track, cached apart"
    );
}

/// A converted track is answered again from memory, until its file
/// changes.
#[foxden_test_database::test]
async fn converted_tracks_are_kept_until_their_file_changes(pool: PgPool) {
    let f = common::fixture(pool).await;
    clip_heat(&f).await;
    let srt = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("subtitle_routes_kept.srt");
    std::fs::write(&srt, "1\n00:00:01,000 --> 00:00:02,000\nFirst\n").expect("write");
    add_sidecars(&f, std::slice::from_ref(&srt)).await;
    let converted = &f.state.media.converted_subtitles;
    let first = get(&f, &subtitles(&f, "0/Stream.vtt"), None).await;
    assert_eq!(first.status, StatusCode::OK);
    assert!(first.text().contains("First"), "{}", first.text());
    assert_eq!(converted.len(), 1, "kept");
    let again = get(&f, &subtitles(&f, "0/Stream.vtt"), None).await;
    assert_eq!(again.body, first.body, "the same answer");
    assert_eq!(converted.len(), 1, "from memory");
    std::fs::write(&srt, "1\n00:00:01,000 --> 00:00:02,000\nSecond, longer\n").expect("write");
    let changed = get(&f, &subtitles(&f, "0/Stream.vtt"), None).await;
    assert!(
        changed.text().contains("Second, longer"),
        "the changed file: {}",
        changed.text()
    );
    assert_eq!(converted.len(), 1, "the older answer replaced");
}

/// Cue text is never markup of a TTML answer, and no subtitle answer is
/// a page a browser would run.
#[foxden_test_database::test]
async fn ttml_answers_escape_the_cues(pool: PgPool) {
    let f = common::fixture(pool).await;
    clip_heat(&f).await;
    let srt = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("subtitle_routes_script.srt");
    std::fs::write(
        &srt,
        "1\n00:00:01,000 --> 00:00:02,000\n\
         <html:script xmlns:html=\"http://www.w3.org/1999/xhtml\">alert(1)</html:script> <i>x</i>\n",
    )
    .expect("write");
    add_sidecars(&f, &[srt]).await;
    let ttml = get(&f, &subtitles(&f, "0/Stream.ttml"), None).await;
    assert_eq!(ttml.status, StatusCode::OK);
    let text = ttml.text();
    assert!(!text.contains("<html:script"), "{text}");
    assert!(
        text.contains("&lt;html:script") && text.contains("<span style=\"italic\">x</span>"),
        "{text}"
    );
    assert_eq!(ttml.headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    assert_eq!(ttml.headers[header::CONTENT_SECURITY_POLICY], "sandbox");
}

#[foxden_test_database::test]
async fn embedded_pgs_as_it_is(pool: PgPool) {
    let f = common::fixture(pool).await;
    heat_as(&f, "pgs_subs.mkv").await;
    let pgs = get(&f, &subtitles(&f, "1/Stream.pgssub"), None).await;
    assert_eq!(pgs.status, StatusCode::OK);
    let oracle = std::fs::read(media("pgs_subs.1.sup")).expect("oracle");
    assert_eq!(pgs.body, oracle, "ffmpeg's .sup copy");
    let text = get(&f, &subtitles(&f, "1/Stream.srt"), None).await;
    assert_eq!(text.status, StatusCode::BAD_REQUEST, "no parser for PGS");
}

#[foxden_test_database::test]
async fn playback_info_extracts_ahead(pool: PgPool) {
    let f = common::fixture(pool).await;
    heat_as(&f, "pgs_subs.mkv").await;
    let id = f.heat.id.as_uuid();
    let info = get(
        &f,
        &format!("/Items/{id}/PlaybackInfo"),
        Some("admin-token"),
    )
    .await;
    assert_eq!(info.status, StatusCode::OK);
    let track = foxden_media::subtitles::SubtitleCache::new(&f.data_path, id).track_path(
        1,
        foxden_media::subtitles::extracted_format::ExtractedFormat::PgsSub,
    );
    let mut waited = 0;
    while !track.exists() && waited < 100 {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        waited += 1;
    }
    let oracle = std::fs::read(media("pgs_subs.1.sup")).expect("oracle");
    assert_eq!(
        std::fs::read(&track).expect("extracted without a subtitle request"),
        oracle,
        "the image track, extracted when PlaybackInfo answered"
    );
}

#[foxden_test_database::test]
async fn stream_errors(pool: PgPool) {
    let f = common::fixture(pool).await;
    clip_heat(&f).await;
    let missing = get(&f, &subtitles(&f, "7/Stream.srt"), None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND, "no such stream");
    let other = uuid::Uuid::from_u128(0x5eed);
    let unknown = get(
        &f,
        &format!("/Videos/{other}/{}/Subtitles/1/Stream.srt", other.simple()),
        None,
    )
    .await;
    assert_eq!(unknown.status, StatusCode::BAD_REQUEST, "unknown item");
    let format = get(&f, &subtitles(&f, "1/Stream.pgs"), None).await;
    assert_eq!(format.status, StatusCode::BAD_REQUEST, "no writer");
}

#[foxden_test_database::test]
async fn hls_subtitle_playlist(pool: PgPool) {
    let f = common::fixture(pool).await;
    clip_heat(&f).await;
    let uri = format!("{}?segmentLength=1", subtitles(&f, "2/subtitles.m3u8"));
    let anonymous = get(&f, &uri, None).await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);
    let playlist = get(&f, &uri, Some("admin-token")).await;
    assert_eq!(playlist.status, StatusCode::OK);
    assert_eq!(playlist.content_type(), "application/vnd.apple.mpegurl");
    let text = playlist.text();
    assert!(
        text.starts_with("#EXTM3U\n#EXT-X-TARGETDURATION:1\n#EXT-X-VERSION:3\n")
            && text.contains(
                "#EXTINF:1,\nstream.vtt?CopyTimestamps=true&AddVttTimeMap=true\
                 &StartPositionTicks=0&EndPositionTicks=10000000&ApiKey=admin-token\n"
            )
            && text.ends_with("#EXT-X-ENDLIST\n"),
        "{text}"
    );
    // The segment URLs are relative and lowercase; the server rewrites
    // them to the route's casing before routing (foxden-server).
    let lowercase = subtitles(&f, "2/stream.vtt");
    let canonical = foxden_api::api_route_paths()
        .canonicalize(&lowercase)
        .expect("rewritten");
    assert_eq!(
        canonical,
        subtitles(&f, "2/Stream.vtt"),
        "routes ignore case"
    );
    let segment = get(
        &f,
        &format!(
            "{canonical}?CopyTimestamps=true&AddVttTimeMap=true&StartPositionTicks=0\
             &EndPositionTicks=10000000&ApiKey=admin-token"
        ),
        None,
    )
    .await;
    assert_eq!(segment.status, StatusCode::OK);
    assert!(
        segment.text().contains("<i>One</i> & two"),
        "{}",
        segment.text()
    );
    let without = get(&f, &subtitles(&f, "2/subtitles.m3u8"), Some("admin-token")).await;
    assert_eq!(
        without.status,
        StatusCode::BAD_REQUEST,
        "segmentLength is required"
    );
}

/// The anonymous stream route hides the items of a library a user owns,
/// as every lookup without a user does; its owner still gets them.
#[foxden_test_database::test]
async fn owned_libraries_stay_hidden_from_anonymous_callers(pool: PgPool) {
    let f = common::fixture(pool).await;
    clip_heat(&f).await;
    let owner = f.users[1];
    sqlx::query("UPDATE libraries SET owner_id = $1 WHERE id = $2")
        .bind(owner)
        .bind(f.movies.id.as_uuid())
        .execute(f.database.pool())
        .await
        .expect("owned");
    let uri = subtitles(&f, "2/Stream.srt");
    assert_eq!(
        get(&f, &uri, None).await.status,
        StatusCode::BAD_REQUEST,
        "as an unknown item"
    );
    assert_eq!(
        get(&f, &uri, Some("erin-token")).await.status,
        StatusCode::OK,
        "its owner"
    );
}
