//! The rustpiped sync (P20.9c): a linked user's channels become series,
//! each year of videos a season, videos episodes, against a fake
//! rustpiped that pages its feed; and their playback (P20.9d) from the
//! fake's HLS playlists.

use crate::common;

use std::collections::HashMap;
use std::io::Cursor;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::time::Duration;

use axum::Json;
use axum::Router;
use axum::body::Body;
use axum::extract::Path;
use axum::extract::Query;
use axum::extract::State;
use axum::http::Method;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use image::RgbImage;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;
use tower::ServiceExt;

use common::Fixture;

/// 2025-06-01, 2026-03-01 and 2026-04-01, in Unix milliseconds.
const JUNE_2025: i64 = 1_748_736_000_000;
const MARCH_2026: i64 = 1_772_323_200_000;
const APRIL_2026: i64 = 1_775_001_600_000;

/// Whether the fake still lists the second channel.
#[derive(Clone)]
struct Fake {
    address: String,
    second_channel: Arc<AtomicBool>,
    /// Whether the feed has found an older video late.
    late_video: Arc<AtomicBool>,
    /// Whether the Twitch channel is live.
    live_now: Arc<AtomicBool>,
    /// The watch history, and what was sent to it.
    history: Arc<Mutex<Vec<Value>>>,
    history_log: Arc<Mutex<Vec<String>>>,
    /// Whether the fake's picture addresses have expired.
    pictures_gone: Arc<AtomicBool>,
    /// Whether the feed has two videos of this week.
    fresh: Arc<AtomicBool>,
    /// Whether rustpiped has learned their flags since (one is
    /// age-restricted, the other members-only).
    flags_learned: Arc<AtomicBool>,
    /// What rustpiped says of the ended broadcast: "live" (not settled
    /// yet), "vod" (saved) or "ended".
    broadcast_now: Arc<Mutex<&'static str>>,
    /// Whether `/x/feed/items` fails (503).
    lookup_fails: Arc<AtomicBool>,
    /// Whether the Twitch channel lists saved broadcasts, and how often
    /// the list was read.
    saved_vods: Arc<AtomicBool>,
    vod_list_reads: Arc<AtomicUsize>,
    /// Whether the first channel streams on YouTube now.
    youtube_live: Arc<AtomicBool>,
    /// Video a's DASH segments, when its detail names a manifest
    /// (rustpiped with the signed-in DASH route).
    dash: Arc<Mutex<Option<std::path::PathBuf>>>,
    /// Each DASH request: `mpd S<n>`, `<session> <representation>
    /// <part>`, `gone ...` for a dropped stream's, `refused` without the
    /// key.
    dash_log: Arc<Mutex<Vec<String>>>,
    /// How many DASH streams, from the first, end after a segment
    /// (rustpiped's 502); with none, the first is dropped (404) instead.
    dash_stalls: Arc<AtomicUsize>,
    /// Manifest fetches after the first that fail (503) before one
    /// succeeds again.
    manifest_failures: Arc<AtomicUsize>,
    /// The key each video detail was asked for with.
    detail_keys: Arc<Mutex<Vec<String>>>,
    /// The DASH stream's only audio is Opus in WebM (formats YouTube
    /// started sending).
    dash_opus: Arc<AtomicBool>,
}

fn video(fake: &Fake, channel: &str, id: &str, uploaded: i64, extra: &Value) -> Value {
    let mut item = json!({
        "service": "youtube", "channelId": channel, "id": id, "kind": "video",
        "title": format!("Video {id}"), "thumbnail": format!("{}/proxy/vi/{id}.png", fake.address),
        "shortDescription": format!("About {id}"), "duration": 61.5, "views": 3,
        "uploaded": uploaded, "discoveredAt": uploaded + 1000, "isShort": false,
        "membersOnly": null, "ageRestricted": null
    });
    for (key, value) in extra.as_object().expect("object") {
        item[key] = value.clone();
    }
    item
}

async fn subscriptions(State(fake): State<Fake>) -> Json<Value> {
    let mut channels = vec![
        json!({"service": "youtube", "id": "UC1", "name": "First Channel", "available": true,
               "avatar": format!("{}/proxy/ytc/one.png", fake.address)}),
        json!({"service": "twitch", "id": "12826", "name": "Streamer", "handle": "streamer"}),
    ];
    if fake.second_channel.load(Ordering::SeqCst) {
        channels.push(json!({"service": "youtube", "id": "UC2", "name": "Second Channel"}));
    }
    Json(Value::Array(channels))
}

async fn feed(State(fake): State<Fake>, Query(query): Query<HashMap<String, String>>) -> Response {
    let none = json!({});
    if query.contains_key("since") {
        return Json(json!({
            "items": [
                video(&fake, "UC1", "a", JUNE_2025, &none),
                // A custom thumbnail YouTube no longer serves, and the
                // fallback rustpiped offers beside it.
                video(&fake, "UC1", "b", APRIL_2026, &json!({
                    "thumbnail": format!("{}/proxy/vi/b/hq720_custom_1.png", fake.address),
                    "thumbnailFallback": format!("{}/proxy/vi/b/hqdefault.png", fake.address),
                })),
                video(&fake, "UC1", "short", APRIL_2026, &json!({"isShort": true})),
                video(&fake, "UC1", "soon", APRIL_2026,
                      &json!({"kind": "upcoming", "scheduledStartMs": 4_102_444_800_000_i64})),
                video(&fake, "UC1", "premiered", APRIL_2026,
                      &json!({"kind": "upcoming", "uploaded": null, "scheduledStartMs": APRIL_2026 + 1000})),
                video(&fake, "UC1", "members", APRIL_2026, &json!({"membersOnly": true})),
                video(&fake, "UC9", "stranger", APRIL_2026, &none),
                {"service": "twitch", "channelId": "12826", "id": "live-1", "kind": "live",
                 "title": "Broadcast", "live": false, "startedMs": APRIL_2026, "discoveredAt": 5}
            ],
            "nextCursor": "c1"
        }))
        .into_response();
    }
    match query.get("cursor").map(String::as_str) {
        Some("c1") => {
            let mut items = vec![
                video(&fake, "UC1", "c", MARCH_2026, &none),
                video(&fake, "UC2", "d", MARCH_2026, &none),
            ];
            if fake.late_video.load(Ordering::SeqCst) {
                items.push(video(&fake, "UC1", "late", MARCH_2026 - 86_400_000, &none));
            }
            if fake.fresh.load(Ordering::SeqCst) {
                items.push(video(&fake, "UC1", "adult", now_ms() - 86_400_000, &none));
                items.push(video(
                    &fake,
                    "UC1",
                    "club",
                    now_ms() - 2 * 86_400_000,
                    &none,
                ));
            }
            Json(json!({"items": items, "nextCursor": null})).into_response()
        }
        _ => StatusCode::BAD_REQUEST.into_response(),
    }
}

/// `/x/feed/items`: the stored form of the items asked for.
async fn lookup(
    State(fake): State<Fake>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if fake.lookup_fails.load(Ordering::SeqCst) {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let learned = fake.flags_learned.load(Ordering::SeqCst);
    let mut items = Vec::new();
    let mut missing = Vec::new();
    for key in query
        .get("ids")
        .map(String::as_str)
        .unwrap_or_default()
        .split(',')
    {
        match key.splitn(3, ':').collect::<Vec<_>>().as_slice() {
            ["youtube", "UC1", "adult"] => items.push(video(
                &fake,
                "UC1",
                "adult",
                now_ms() - 86_400_000,
                &json!({"ageRestricted": learned}),
            )),
            ["youtube", "UC1", "club"] => items.push(video(
                &fake,
                "UC1",
                "club",
                now_ms() - 2 * 86_400_000,
                &json!({"membersOnly": learned}),
            )),
            ["youtube", "UC1", "stream"] => {
                let started = now_ms() - 3_600_000;
                items.push(if fake.youtube_live.load(Ordering::SeqCst) {
                    video(&fake, "UC1", "stream", started - 86_400_000,
                          &json!({"kind": "live", "live": true, "duration": -1, "startedMs": started}))
                } else {
                    video(&fake, "UC1", "stream", started - 86_400_000,
                          &json!({"duration": 5400, "startedMs": started}))
                });
            }
            ["twitch", "12826", broadcast] => {
                let kind = *fake.broadcast_now.lock().expect("broadcast");
                let mut item = json!({
                    "service": "twitch", "channelId": "12826", "id": broadcast, "kind": kind,
                    "title": "Live now!", "duration": -1, "views": -1, "uploaded": -1,
                    "discoveredAt": APRIL_2026, "startedMs": APRIL_2026, "live": kind == "live",
                    "thumbnail": format!("{}/proxy/avatar.png", fake.address), "isShort": false
                });
                if kind == "vod" {
                    item["vodId"] = json!("2001");
                    item["duration"] = json!(7200);
                    item["expiresAt"] = json!(now_ms() + 30 * 86_400_000);
                    item["thumbnails"] = json!([
                        {"url": format!("{}/proxy/vod-320.png", fake.address), "width": 320, "height": 180},
                        {"url": format!("{}/proxy/vod-1280.png", fake.address), "width": 1280, "height": 720}
                    ]);
                }
                items.push(item);
            }
            _ => missing.push(key.to_owned()),
        }
    }
    Json(json!({"items": items, "missing": missing})).into_response()
}

/// `/x/channels/twitch/{login}/videos`: a recent VOD, an expired one
/// and one older than the first sync reaches, on two pages.
async fn vod_list(
    State(fake): State<Fake>,
    Path(login): Path<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if login != "streamer" {
        return StatusCode::NOT_FOUND.into_response();
    }
    fake.vod_list_reads.fetch_add(1, Ordering::SeqCst);
    if !fake.saved_vods.load(Ordering::SeqCst) {
        return Json(json!({"items": [], "nextCursor": null})).into_response();
    }
    let day = 86_400_000;
    let vod = |id: &str, title: &str, created: i64, expires: i64| {
        json!({"id": id, "title": title, "createdAt": created, "lengthSeconds": 3600,
               "viewCount": 5, "thumbnail": "https://static/{width}x{height}.jpg",
               "thumbnails": [{"url": format!("{}/proxy/{id}.png", fake.address), "width": 640, "height": 360}],
               "expiresAt": expires, "game": "Chess"})
    };
    if query.contains_key("cursor") {
        return Json(json!({
            "items": [vod("3001", "Long ago", now_ms() - 120 * day, now_ms() + day)],
            "nextCursor": "more"
        }))
        .into_response();
    }
    Json(json!({
        "items": [
            vod("3003", "Expired", now_ms() - 5 * day, now_ms() - day),
            vod("3002", "Last week", now_ms() - 7 * day, now_ms() + 50 * day)
        ],
        "nextCursor": "page2"
    }))
    .into_response()
}

fn png() -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    RgbImage::from_pixel(16, 9, image::Rgb([9, 8, 7]))
        .write_to(&mut bytes, image::ImageFormat::Png)
        .expect("png");
    bytes.into_inner()
}

/// Video a's master playlist (two variants, audio apart); video c is
/// gone.
async fn hls(Path(playlist): Path<String>) -> Response {
    match playlist.as_str() {
        "a.m3u8" | "stream.m3u8" => (
            [(header::CONTENT_TYPE, "application/vnd.apple.mpegurl")],
            "#EXTM3U\n\
             #EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a\",NAME=\"Original\",DEFAULT=YES,CHANNELS=\"2\",URI=\"/x/hls/a-audio.m3u8\"\n\
             #EXT-X-STREAM-INF:BANDWIDTH=5000000,RESOLUTION=1920x1080,CODECS=\"avc1.640028,mp4a.40.2\",AUDIO=\"a\"\n\
             /x/hls/a-1080.m3u8\n\
             #EXT-X-STREAM-INF:BANDWIDTH=2500000,RESOLUTION=1280x720,CODECS=\"avc1.64001f,mp4a.40.2\",AUDIO=\"a\"\n\
             /x/hls/a-720.m3u8\n",
        )
            .into_response(),
        _ => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "unplayable", "message": "This video is private"})),
        )
            .into_response(),
    }
}

/// Video a's detail: an HTML description, two chapters, a subtitle;
/// with DASH, its manifest and formats.
async fn detail(
    State(fake): State<Fake>,
    Path(video): Path<String>,
    headers: axum::http::HeaderMap,
) -> Response {
    if video != "a" {
        return StatusCode::NOT_FOUND.into_response();
    }
    let key = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    fake.detail_keys.lock().expect("keys").push(key);
    let mut answer = detail_of_a(&fake);
    if fake.dash.lock().expect("dash").is_some() {
        answer["dash"] = json!(format!("{}/x/dash/a.mpd", fake.address));
        let format = |itag: u64, mime: &str, codec: &str, bitrate: u64, height: u64| {
            json!({"itag": itag, "url": "", "mimeType": mime, "codec": codec,
                   "bitrate": bitrate, "width": height * 16 / 9, "height": height,
                   "fps": 25, "videoOnly": height > 0, "contentLength": 0})
        };
        answer["videoStreams"] = json!([
            format(137, "video/mp4", "avc1.640028", 4_000_000, 1080),
            format(136, "video/mp4", "avc1.64001e", 1_000_000, 360)
        ]);
        answer["audioStreams"] = json!([format(140, "audio/mp4", "mp4a.40.2", 130_000, 0)]);
    }
    Json(answer).into_response()
}

fn detail_of_a(fake: &Fake) -> Value {
    json!({
        "title": "Video a",
        "description": "<p>Full <b>text</b><br>line two &amp; more</p>",
        "chapters": [
            {"title": "Intro", "image": format!("{}/proxy/chapter0.png", fake.address), "start": 0},
            {"title": "Main", "image": null, "start": 90}
        ],
        "subtitles": [{
            "url": format!("{}/subs/a.vtt", fake.address),
            "mimeType": "text/vtt",
            "name": "English",
            "code": "en",
            "autoGenerated": true
        }]
    })
}

fn has_key(headers: &axum::http::HeaderMap) -> bool {
    headers
        .get(header::AUTHORIZATION)
        .is_some_and(|value| value == "Key key")
}

/// Video a's manifest in rustpiped's signed-in shape: a `SegmentList` of
/// absolute addresses per representation, of a stream session of its
/// own (`S1`, `S2`, ...); only with the key.
async fn dash_manifest(State(fake): State<Fake>, headers: axum::http::HeaderMap) -> Response {
    let mut log = fake.dash_log.lock().expect("log");
    if !has_key(&headers) {
        log.push("refused".to_owned());
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(folder) = fake.dash.lock().expect("dash").clone() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let session = log.iter().filter(|line| line.starts_with("mpd")).count() + 1;
    if session > 1
        && fake
            .manifest_failures
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |left| {
                left.checked_sub(1)
            })
            .is_ok()
    {
        log.push("manifest failed".to_owned());
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    log.push(format!("mpd S{session}"));
    let list = |file: &str, representation: &str| {
        let count = std::fs::read_dir(&folder)
            .expect("segments")
            .filter(|entry| {
                let name = entry.as_ref().expect("entry").file_name();
                name.to_string_lossy()
                    .starts_with(&format!("chunk-{file}-"))
            })
            .count();
        let base = format!("{}/proxy/sabr/S{session}/{representation}", fake.address);
        let mut text = format!(
            "<SegmentList timescale=\"1000\" duration=\"2000\">\
             <Initialization sourceURL=\"{base}/init?expire=1&amp;qhash=H\"/>"
        );
        // A later stream lists from the segments it has measured: the
        // positions differ, the sequence numbers do not.
        let first = if session == 1 { 1 } else { 2 };
        for part in first..=count {
            text.push_str(&format!(
                "<SegmentURL media=\"{base}/{part}?expire=1&amp;qhash=H\"/>"
            ));
        }
        text.push_str("</SegmentList>");
        text
    };
    let (audio, audio_file, audio_mime, audio_codec) = if fake.dash_opus.load(Ordering::Relaxed) {
        ("251", "2", "audio/webm", "opus")
    } else {
        ("140", "1", "audio/mp4", "mp4a.40.2")
    };
    let manifest = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
         <MPD xmlns=\"urn:mpeg:dash:schema:mpd:2011\" profiles=\"urn:mpeg:dash:profile:isoff-on-demand:2011\" \
          type=\"static\" minBufferTime=\"PT1.5S\" mediaPresentationDuration=\"PT6S\"><Period>\
         <AdaptationSet contentType=\"audio\" mimeType=\"{audio_mime}\">\
         <Representation id=\"{audio}\" codecs=\"{audio_codec}\" bandwidth=\"130000\">\
         <AudioChannelConfiguration schemeIdUri=\"urn:mpeg:dash:23003:3:audio_channel_configuration:2011\" value=\"1\"/>\
         {}</Representation></AdaptationSet>\
         <AdaptationSet contentType=\"video\" mimeType=\"video/mp4\">\
         <Representation id=\"136\" codecs=\"avc1.64001e\" bandwidth=\"1000000\" width=\"640\" height=\"360\" frameRate=\"25\">\
         {}</Representation></AdaptationSet></Period></MPD>",
        list(audio_file, audio),
        list("0", "136"),
    );
    ([(header::CONTENT_TYPE, "application/dash+xml")], manifest).into_response()
}

/// A segment of video a's stream; the first stream is dropped after its
/// first segment (a playback paused past rustpiped's idle limit), and
/// the next one lists from its second.
async fn dash_segment(
    State(fake): State<Fake>,
    Path((session, representation, part)): Path<(String, String, String)>,
    headers: axum::http::HeaderMap,
) -> Response {
    let mut log = fake.dash_log.lock().expect("log");
    if !has_key(&headers) {
        log.push("refused".to_owned());
        return StatusCode::FORBIDDEN.into_response();
    }
    let number: usize = session.trim_start_matches('S').parse().unwrap_or(0);
    let stalled = number <= fake.dash_stalls.load(Ordering::Relaxed);
    if (session == "S1" || stalled) && part != "init" && part != "1" {
        log.push(format!("gone {session} {representation} {part}"));
        if stalled {
            let text = "the stream ended (session:stalled)";
            return (
                StatusCode::BAD_GATEWAY,
                [(header::CONTENT_TYPE, "text/plain")],
                text,
            )
                .into_response();
        }
        return StatusCode::NOT_FOUND.into_response();
    }
    log.push(format!("{session} {representation} {part}"));
    let Some(folder) = fake.dash.lock().expect("dash").clone() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let (file, extension) = match representation.as_str() {
        "136" => ("0", "m4s"),
        "251" => ("2", "webm"),
        _ => ("1", "m4s"),
    };
    let name = if part == "init" {
        format!("init-{file}.{extension}")
    } else {
        format!("chunk-{file}-{part}.{extension}")
    };
    match std::fs::read(folder.join(name)) {
        Ok(bytes) => ([(header::CONTENT_TYPE, "video/mp4")], bytes).into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn fake_rustpiped() -> Fake {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("binds");
    let fake = Fake {
        address: format!("http://{}", listener.local_addr().expect("address")),
        second_channel: Arc::new(AtomicBool::new(true)),
        pictures_gone: Arc::new(AtomicBool::new(false)),
        late_video: Arc::new(AtomicBool::new(false)),
        live_now: Arc::new(AtomicBool::new(false)),
        history: Arc::new(Mutex::new(vec![json!({
            "service": "youtube", "id": "b", "position": 30, "watchedAt": now_ms() - 60_000
        })])),
        history_log: Arc::new(Mutex::new(Vec::new())),
        fresh: Arc::new(AtomicBool::new(false)),
        flags_learned: Arc::new(AtomicBool::new(false)),
        broadcast_now: Arc::new(Mutex::new("ended")),
        lookup_fails: Arc::new(AtomicBool::new(false)),
        saved_vods: Arc::new(AtomicBool::new(false)),
        vod_list_reads: Arc::new(AtomicUsize::new(0)),
        youtube_live: Arc::new(AtomicBool::new(false)),
        dash: Arc::new(Mutex::new(None)),
        dash_log: Arc::new(Mutex::new(Vec::new())),
        dash_stalls: Arc::new(AtomicUsize::new(0)),
        manifest_failures: Arc::new(AtomicUsize::new(0)),
        detail_keys: Arc::new(Mutex::new(Vec::new())),
        dash_opus: Arc::new(AtomicBool::new(false)),
    };
    let app = Router::new()
        .route("/x/subscriptions", routing::get(subscriptions))
        .route("/x/feed", routing::get(feed))
        .route("/x/feed/items", routing::get(lookup))
        .route("/x/channels/twitch/{login}/videos", routing::get(vod_list))
        .route(
            "/x/hls/twitch/vod/{playlist}",
            routing::get(|| async {
                "#EXTM3U\n\
                 #EXT-X-STREAM-INF:BANDWIDTH=3000000,RESOLUTION=1280x720,CODECS=\"avc1.4D401F,mp4a.40.2\"\n\
                 /x/hls/twitch/vod-720p.m3u8\n"
            }),
        )
        .route("/x/hls/{playlist}", routing::get(hls))
        .route(
            "/x/history",
            routing::get(|State(fake): State<Fake>| async move {
                let mut items = fake.history.lock().expect("history").clone();
                items.sort_by_key(|entry| std::cmp::Reverse(entry["watchedAt"].as_i64()));
                Json(json!({"items": items, "nextBefore": null}))
            })
            .post(|State(fake): State<Fake>, Json(body): Json<Value>| async move {
                let video = body["videoId"].as_str().expect("videoId").to_owned();
                // rustpiped takes whole seconds only.
                let Some(position) = body["position"].as_u64() else {
                    return (StatusCode::BAD_REQUEST, Json(json!({"error": "bad position"})));
                };
                fake.history_log
                    .lock()
                    .expect("log")
                    .push(format!("POST {video} {position}"));
                let mut history = fake.history.lock().expect("history");
                history.retain(|entry| entry["id"] != video.as_str());
                history.push(json!({
                    "service": "youtube", "id": video, "position": position, "watchedAt": now_ms()
                }));
                (StatusCode::OK, Json(json!({"ok": true})))
            }),
        )
        .route(
            "/x/history/{video}",
            routing::delete(|State(fake): State<Fake>, Path(video): Path<String>| async move {
                fake.history_log
                    .lock()
                    .expect("log")
                    .push(format!("DELETE {video}"));
                fake.history
                    .lock()
                    .expect("history")
                    .retain(|entry| entry["id"] != video.as_str());
                Json(json!({"ok": true}))
            }),
        )
        .route(
            "/x/live",
            routing::get(|State(fake): State<Fake>| async move {
                if fake.youtube_live.load(Ordering::SeqCst) {
                    return Json(json!({"items": [{
                        "service": "youtube", "id": "UC1", "login": null, "name": "First Channel",
                        "title": "Stream", "viewers": 40, "startedMs": now_ms() - 3_600_000,
                        "itemId": "stream", "thumbnails": [],
                        "thumbnail": format!("{}/proxy/vi/stream.png", fake.address)
                    }]}));
                }
                if !fake.live_now.load(Ordering::SeqCst) {
                    return Json(json!({"items": []}));
                }
                Json(json!({"items": [{
                    "service": "twitch", "id": "12826", "login": "streamer", "name": "Streamer",
                    "title": "Live now!", "viewers": 12, "startedMs": APRIL_2026,
                    "itemId": format!("live-{APRIL_2026}"),
                    "thumbnails": [{"url": format!("{}/proxy/preview.png", fake.address), "width": 640, "height": 360}]
                }]}))
            }),
        )
        .route(
            "/x/hls/twitch/streamer.m3u8",
            routing::get(|| async {
                "#EXTM3U\n\
                 #EXT-X-STREAM-INF:BANDWIDTH=3000000,RESOLUTION=1280x720,CODECS=\"avc1.4D401F,mp4a.40.2\"\n\
                 /x/hls/twitch/720p.m3u8\n"
            }),
        )
        .route("/x/streams/youtube/{video}", routing::get(detail))
        .route("/x/dash/{video}", routing::get(dash_manifest))
        .route(
            "/proxy/sabr/{session}/{representation}/{part}",
            routing::get(dash_segment),
        )
        .route(
            "/subs/a.vtt",
            routing::get(|| async { "WEBVTT\n\n00:00:01.000 --> 00:00:02.000\nHello\n" }),
        )
        .route(
            "/proxy/{*picture}",
            routing::get(|State(fake): State<Fake>, Path(picture): Path<String>| async move {
                if fake.pictures_gone.load(Ordering::SeqCst) {
                    return StatusCode::FORBIDDEN.into_response();
                }
                if picture.contains("custom") {
                    return StatusCode::NOT_FOUND.into_response();
                }
                ([(header::CONTENT_TYPE, "image/png")], png()).into_response()
            }),
        )
        .with_state(fake.clone());
    tokio::spawn(async move { axum::serve(listener, app).await });
    fake
}

fn json_body(body: &str) -> Value {
    serde_json::from_str(body).expect("JSON")
}

/// Erin's items of `kinds` below `parent`, by name.
async fn items(f: &Fixture, parent: &str, kinds: &str) -> Vec<Value> {
    let uri = format!(
        "/Items?ParentId={parent}&Recursive=true&IncludeItemTypes={kinds}&SortBy=SortName&Fields=Overview,Path,DateCreated&IsMissing=false"
    );
    let (status, body) = common::get(f, "erin-token", &uri).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    json_body(&body)["Items"].as_array().expect("items").clone()
}

fn names(items: &[Value]) -> Vec<&str> {
    items
        .iter()
        .map(|item| item["Name"].as_str().expect("name"))
        .collect()
}

/// The status of erin's GET of `uri` (a body that is not text).
async fn status_of(f: &Fixture, uri: &str) -> StatusCode {
    status_with(f, uri, Some("erin-token")).await
}

/// The status of `GET uri` with `token`, or without one.
async fn status_with(f: &Fixture, uri: &str, token: Option<&str>) -> StatusCode {
    let mut request = Request::builder().uri(uri);
    if let Some(token) = token {
        request = request.header(
            header::AUTHORIZATION,
            format!(r#"MediaBrowser Token="{token}""#),
        );
    }
    let request = request.body(Body::empty()).expect("request");
    f.app
        .clone()
        .oneshot(request)
        .await
        .expect("infallible")
        .status()
}

/// The rustpiped sync task's id.
async fn sync_task(f: &Fixture) -> String {
    let (status, body) = common::get(f, "admin-token", "/ScheduledTasks").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let tasks = json_body(&body);
    let task = tasks
        .as_array()
        .expect("tasks")
        .iter()
        .find(|task| task["Key"] == "RustpipedSync")
        .expect("the sync task")
        .clone();
    assert_eq!(task["Name"], "Sync Renard subscriptions", "English, ours");
    assert_eq!(
        task["Triggers"][0]["IntervalTicks"],
        15 * 60 * 10_000_000_i64,
        "every 15 minutes"
    );
    task["Id"].as_str().expect("id").to_owned()
}

/// Runs the task and waits until it completed.
async fn run_task(f: &Fixture, id: &str) {
    let uri = format!("/ScheduledTasks/Running/{id}");
    let (status, body) = common::post(f, "admin-token", &uri, &json!(null)).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    for _ in 0..600 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        let (_, body) = common::get(f, "admin-token", &format!("/ScheduledTasks/{id}")).await;
        let task = json_body(&body);
        if task["State"] == "Idle" && !task["LastExecutionResult"].is_null() {
            assert_eq!(task["LastExecutionResult"]["Status"], "Completed", "{task}");
            return;
        }
    }
    panic!("the task did not finish");
}

#[foxden_test_database::test]
async fn subscriptions_become_series_seasons_and_episodes(pool: PgPool) {
    let f = common::fixture(pool).await;
    let [_, erin] = f.users;
    let fake = fake_rustpiped().await;
    let (status, _) = common::post(
        &f,
        "admin-token",
        "/foxden/Rustpiped/Settings",
        &json!({"Address": fake.address}),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let link = format!("/foxden/Users/{erin}/Rustpiped");
    let (status, body) = common::post(&f, "erin-token", &link, &json!({"ApiKey": "key"})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let library = json_body(&body)["LibraryId"]
        .as_str()
        .expect("library")
        .to_owned();
    let task = sync_task(&f).await;
    // The link starts a sync; the task runs after it (one at a time).
    run_task(&f, &task).await;

    let series = items(&f, &library, "Series").await;
    assert_eq!(
        names(&series),
        ["First Channel", "Second Channel", "Streamer"],
        "YouTube and Twitch channels"
    );
    let first = series[0]["Id"].as_str().expect("id").to_owned();
    let seasons = items(&f, &first, "Season").await;
    assert_eq!(names(&seasons), ["2025", "2026"], "a season per year");
    assert_eq!(seasons[1]["IndexNumber"], 2026);
    let episodes = items(&f, &first, "Episode").await;
    assert_eq!(
        names(&episodes),
        ["Video a", "Video c", "Video b", "Video premiered"],
        "by season and number; no Shorts, members-only or other channels' videos; a premiere once its time came"
    );
    let b = &episodes[2];
    assert_eq!(
        (&b["ParentIndexNumber"], &b["IndexNumber"]),
        (&json!(2026), &json!(2)),
        "numbered by upload within the year: {b}"
    );
    assert_eq!(b["RunTimeTicks"], 615_000_000);
    assert_eq!(b["Overview"], "About b");
    assert_eq!(b["SeriesName"], "First Channel");
    assert_eq!(b["PremiereDate"], "2026-04-01T00:00:00.0000000Z");
    assert_eq!(
        b["DateCreated"], "2026-04-01T00:00:00.0000000Z",
        "added when released, not when rustpiped saw it: Recently Added follows the feed"
    );
    assert!(
        b["Path"]
            .as_str()
            .expect("path")
            .starts_with("rustpiped://"),
        "{b}"
    );

    let picture = format!("/Items/{}/Images/Primary", b["Id"].as_str().expect("id"));
    fake.pictures_gone.store(true, Ordering::SeqCst);
    assert_eq!(
        status_of(&f, &picture).await,
        StatusCode::OK,
        "the thumbnail (its fallback: the custom one is gone), fetched at sync, outlives \
         rustpiped's address"
    );
    assert_eq!(
        status_with(&f, &picture, None).await,
        StatusCode::OK,
        "<img> requests carry no token: the owner's pictures are served without one"
    );
    assert_eq!(
        status_with(&f, &picture, Some("admin-token")).await,
        StatusCode::NOT_FOUND,
        "another user's token still finds nothing of erin's"
    );
    let (status, _) = common::get(&f, "admin-token", &format!("/Items/{first}")).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "erin's alone");

    let unaired = format!(
        "/Items?ParentId={first}&Recursive=true&IncludeItemTypes=Episode&IsMissing=true&Fields=DateCreated"
    );
    let (status, body) = common::get(&f, "erin-token", &unaired).await;
    assert_eq!(status, StatusCode::OK);
    let soon = json_body(&body)["Items"][0].clone();
    assert_eq!(
        soon["Name"], "Video soon",
        "a premiere to come: an unaired episode"
    );
    let b_id = b["Id"].as_str().expect("id").to_owned();
    let (status, _) = common::post(
        &f,
        "erin-token",
        &format!("/UserPlayedItems/{b_id}"),
        &json!(null),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // Stored before release dates counted (rustpiped's discovery time);
    // the next feed page does not send b again.
    sqlx::query("UPDATE items SET date_created = now() WHERE id = $1")
        .bind(uuid::Uuid::parse_str(&b_id).expect("an id"))
        .execute(f.database.pool())
        .await
        .expect("dated by discovery");
    fake.second_channel.store(false, Ordering::SeqCst);
    fake.late_video.store(true, Ordering::SeqCst);
    run_task(&f, &task).await;
    let (_, body) = common::get(
        &f,
        "erin-token",
        &format!("/Items/{b_id}?Fields=DateCreated"),
    )
    .await;
    let renumbered = json_body(&body);
    assert_eq!(
        renumbered["DateCreated"], "2026-04-01T00:00:00.0000000Z",
        "a stored episode the feed does not resend is dated by its release too"
    );
    let (_, body) = common::get(&f, "erin-token", &unaired).await;
    assert_eq!(
        json_body(&body)["Items"][0]["DateCreated"],
        soon["DateCreated"],
        "a premiere to come keeps its date: a sync that changes nothing saves nothing"
    );
    assert_eq!(
        renumbered["IndexNumber"], 3,
        "a late, older video moved it on"
    );
    assert_eq!(
        renumbered["UserData"]["Played"], true,
        "its played state stayed with it"
    );
    let series = items(&f, &library, "Series").await;
    assert_eq!(
        names(&series),
        ["First Channel", "Streamer"],
        "unsubscribed: gone"
    );
    let episodes = items(&f, &library, "Episode").await;
    assert_eq!(
        names(&episodes),
        [
            "Video a",
            "Video late",
            "Video c",
            "Video b",
            "Video premiered"
        ],
        "kept, not repeated"
    );
}

/// Links erin to `fake` and syncs; erin's library id.
async fn link_and_sync(f: &Fixture, fake: &Fake) -> String {
    let [_, erin] = f.users;
    let (status, _) = common::post(
        f,
        "admin-token",
        "/foxden/Rustpiped/Settings",
        &json!({"Address": fake.address}),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "address saved");
    let link = format!("/foxden/Users/{erin}/Rustpiped");
    let (status, body) = common::post(f, "erin-token", &link, &json!({"ApiKey": "key"})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let task = sync_task(f).await;
    run_task(f, &task).await;
    json_body(&body)["LibraryId"]
        .as_str()
        .expect("library")
        .to_owned()
}

/// A profile that plays HLS of H.264 and AAC directly, else transcodes
/// to HLS.
fn hls_profile() -> Value {
    json!({
        "DirectPlayProfiles": [
            {"Container": "hls", "Type": "Video", "VideoCodec": "h264", "AudioCodec": "aac"}
        ],
        "TranscodingProfiles": [
            {"Container": "ts", "Type": "Video", "Protocol": "hls", "VideoCodec": "h264",
             "AudioCodec": "aac", "Context": "Streaming"}
        ]
    })
}

#[foxden_test_database::test]
async fn videos_play_from_rustpiped(pool: PgPool) {
    let f = common::fixture(pool).await;
    let [_, erin] = f.users;
    let fake = fake_rustpiped().await;
    let library = link_and_sync(&f, &fake).await;
    let episodes = items(&f, &library, "Episode").await;
    let id_of = |name: &str| {
        episodes
            .iter()
            .find(|episode| episode["Name"] == name)
            .and_then(|episode| episode["Id"].as_str())
            .expect("the episode")
            .to_owned()
    };
    let a = id_of("Video a");

    let uri = format!("/Items/{a}/PlaybackInfo?UserId={erin}");
    let body = json!({"DeviceProfile": hls_profile(), "MaxStreamingBitrate": 3_000_000});
    let (status, answer) = common::post(&f, "erin-token", &uri, &body).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let source = &json_body(&answer)["MediaSources"][0];
    assert_eq!(
        source["Path"],
        format!("{}/x/hls/a.m3u8?maxHeight=720", fake.address),
        "the master, capped to the variant within 3 Mbit/s: {source}"
    );
    assert_eq!(source["Protocol"], "Http", "over HTTP");
    assert_eq!(source["IsRemote"], true, "remote");
    assert_eq!(source["Container"], "hls", "HLS");
    assert_eq!(
        source["SupportsDirectPlay"], true,
        "played directly: {source}"
    );
    assert_eq!(source["MediaStreams"][0]["Codec"], "h264", "its video");
    assert_eq!(source["MediaStreams"][0]["Height"], 720, "720p");
    assert_eq!(source["MediaStreams"][1]["Codec"], "aac", "its audio");

    let mp4_only = json!({"DeviceProfile": {
        "DirectPlayProfiles": [{"Container": "mp4", "Type": "Video"}],
        "TranscodingProfiles": hls_profile()["TranscodingProfiles"]
    }});
    let (status, answer) = common::post(&f, "erin-token", &uri, &mp4_only).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let source = &json_body(&answer)["MediaSources"][0];
    assert_eq!(source["SupportsDirectPlay"], false, "not HLS: {source}");
    assert!(
        source["TranscodingUrl"]
            .as_str()
            .is_some_and(|url| url.contains("master.m3u8")),
        "transcoded to HLS by the server: {source}"
    );

    let request = Request::builder()
        .uri(format!("/Videos/{a}/stream?static=true"))
        .header(header::AUTHORIZATION, r#"MediaBrowser Token="erin-token""#)
        .body(Body::empty())
        .expect("request");
    let response = f.app.clone().oneshot(request).await.expect("infallible");
    assert_eq!(
        response.status(),
        StatusCode::TEMPORARY_REDIRECT,
        "the file is rustpiped's"
    );
    assert_eq!(
        response.headers()[header::LOCATION],
        format!("{}/x/hls/a.m3u8?maxHeight=1080", fake.address).as_str(),
        "to the master"
    );

    let c = id_of("Video c");
    let uri = format!("/Items/{c}/PlaybackInfo?UserId={erin}");
    let (status, answer) = common::post(
        &f,
        "erin-token",
        &uri,
        &json!({"DeviceProfile": hls_profile()}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        json_body(&answer)["ErrorCode"],
        "NoCompatibleStream",
        "rustpiped cannot play it"
    );
}

/// Video a's DASH segments (H.264 and AAC, 2 s each), made by ffmpeg
/// in `folder`.
fn make_dash_segments(folder: &std::path::Path) {
    let tools = std::env::var_os("JELLYFIN_FFMPEG_DIR")
        .map(std::path::PathBuf::from)
        .expect("JELLYFIN_FFMPEG_DIR is set (the fixture found ffmpeg)");
    let status = std::process::Command::new(tools.join("ffmpeg"))
        .current_dir(folder)
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args([
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=640x360:rate=25:duration=6",
        ])
        .args(["-f", "lavfi", "-i", "sine=frequency=440:duration=6"])
        .args(["-map", "0:v", "-map", "1:a", "-c:v", "libx264", "-g", "50"])
        .args([
            "-c:a",
            "aac",
            "-ac",
            "1",
            "-f",
            "dash",
            "-seg_duration",
            "2",
        ])
        .args(["-init_seg_name", "init-$RepresentationID$.m4s"])
        .args(["-media_seg_name", "chunk-$RepresentationID$-$Number$.m4s"])
        .arg("made.mpd")
        .status()
        .expect("ffmpeg runs");
    assert!(status.success(), "the segments are made");
    // The audio again as Opus in WebM, as YouTube may send it alone.
    let status = std::process::Command::new(tools.join("ffmpeg"))
        .current_dir(folder)
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(["-f", "lavfi", "-i", "sine=frequency=440:duration=6"])
        .args(["-c:a", "libopus", "-b:a", "64k", "-f", "dash"])
        .args(["-dash_segment_type", "webm", "-seg_duration", "2"])
        .args(["-init_seg_name", "init-2.webm"])
        .args(["-media_seg_name", "chunk-2-$Number$.webm"])
        .arg("opus.mpd")
        .status()
        .expect("ffmpeg runs");
    assert!(status.success(), "the Opus segments are made");
}

/// The non-comment lines of the playlist at `uri`.
async fn playlist_lines(f: &Fixture, uri: &str) -> Vec<String> {
    let (status, text) = common::get(f, "erin-token", uri).await;
    assert_eq!(status, StatusCode::OK, "{uri}: {text}");
    text.lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(str::to_owned)
        .collect()
}

#[foxden_test_database::test]
async fn videos_play_through_rustpipeds_dash_with_the_key(pool: PgPool) {
    play_through_dash(pool, false).await;
}

#[foxden_test_database::test]
async fn a_stalled_dash_stream_is_opened_again(pool: PgPool) {
    play_through_dash(pool, true).await;
}

#[foxden_test_database::test]
async fn a_video_whose_only_audio_is_opus_plays_with_it(pool: PgPool) {
    let Some(f) = common::fixture_with_real_ffmpeg(pool).await else {
        return;
    };
    let fake = fake_rustpiped().await;
    fake.dash_opus.store(true, Ordering::Relaxed);
    let (folder, parts, _segments) = open_dash_playback(&f, &fake).await;
    for part in &parts[..3] {
        let uri = format!("{folder}{part}");
        assert_eq!(
            status_with(&f, &uri, Some("erin-token")).await,
            StatusCode::OK,
            "{uri}"
        );
    }
    let log = fake.dash_log.lock().expect("log").clone();
    assert!(
        log.iter().any(|line| line.ends_with(" 251 init"))
            && log
                .iter()
                .any(|line| line.starts_with('S') && line.ends_with(" 251 3")),
        "the Opus audio is read: {log:?}"
    );
}

#[foxden_test_database::test]
async fn dash_streams_ending_again_and_again_are_given_up(pool: PgPool) {
    let Some(f) = common::fixture_with_real_ffmpeg(pool).await else {
        return;
    };
    let fake = fake_rustpiped().await;
    fake.dash_stalls.store(usize::MAX, Ordering::Relaxed);
    let (folder, parts, _segments) = open_dash_playback(&f, &fake).await;
    for part in &parts[..3] {
        let _ = status_with(&f, &format!("{folder}{part}"), Some("erin-token")).await;
    }
    let log = fake.dash_log.lock().expect("log").clone();
    let manifests: Vec<&String> = log.iter().filter(|line| line.starts_with("mpd")).collect();
    assert!(
        (2..=4).contains(&manifests.len()),
        "three streams opened again at most: {log:?}"
    );
    let gone = log.iter().filter(|line| line.starts_with("gone")).count();
    assert!(
        gone <= 2 * manifests.len(),
        "a segment of each track per stream, no more: {log:?}"
    );
}

/// A refetch that fails (rustpiped restarting) is one of the three in a
/// row, not the end: the next refused segment opens a stream again.
#[foxden_test_database::test]
async fn a_failed_refetch_is_tried_again(pool: PgPool) {
    let Some(f) = common::fixture_with_real_ffmpeg(pool).await else {
        return;
    };
    let fake = fake_rustpiped().await;
    fake.dash_stalls.store(1, Ordering::Relaxed);
    fake.manifest_failures.store(1, Ordering::Relaxed);
    let (folder, parts, _segments) = open_dash_playback(&f, &fake).await;
    for part in &parts[..3] {
        let _ = status_with(&f, &format!("{folder}{part}"), Some("erin-token")).await;
    }
    let log = fake.dash_log.lock().expect("log").clone();
    let failed = log
        .iter()
        .position(|line| line == "manifest failed")
        .expect("a refetch failed");
    let reopened = log
        .iter()
        .position(|line| line == "mpd S2")
        .expect("opened again after it");
    assert!(failed < reopened, "{log:?}");
    assert!(
        log.iter().any(|line| line.starts_with("S2 136 ")),
        "read on from the stream opened again: {log:?}"
    );
}

#[foxden_test_database::test]
async fn a_resumed_video_is_read_from_a_segment_before_the_position(pool: PgPool) {
    let Some(f) = common::fixture_with_real_ffmpeg(pool).await else {
        return;
    };
    let fake = fake_rustpiped().await;
    let (folder, parts, _segments) = open_dash_playback(&f, &fake).await;
    let first = format!("{folder}{}", parts[0]);
    assert_eq!(
        status_with(&f, &first, Some("erin-token")).await,
        StatusCode::OK
    );
    // Far enough from the first ffmpeg that it is started again there,
    // as a player resuming a video asks.
    let (index, part) = parts
        .iter()
        .enumerate()
        .find(|(_, part)| part.contains("hls1/main/3."))
        .expect("a fourth segment");
    let _ = status_with(&f, &format!("{folder}{part}"), Some("erin-token")).await;
    let commands = logged_commands(&f);
    let restarted = commands
        .lines()
        .find(|command| command.contains(&format!("-start_number {index} ")))
        .unwrap_or_else(|| panic!("restarted at segment {index}: {commands}"));
    let seek = restarted
        .split_once("-ss ")
        .and_then(|(_, rest)| rest.split_once(' '))
        .map(|(time, _)| time)
        .expect("a seek");
    let segment_start = segment_start_seconds(part);
    // ffmpeg's HLS reader would start the video at the first keyframe
    // after the seek: one rustpiped segment (2 s) earlier, a segment
    // start, is a keyframe at or before the position (the 0.5 s is
    // Jellyfin's own for copied video).
    assert_eq!(
        seek,
        time_parameter(segment_start + 0.5 - 2.0),
        "{restarted}"
    );
}

/// The start of the server's HLS segment at `part` (its `runtimeTicks`),
/// in seconds.
fn segment_start_seconds(part: &str) -> f64 {
    let ticks: i64 = part
        .split(['?', '&'])
        .find_map(|pair| pair.strip_prefix("runtimeTicks="))
        .and_then(|value| value.parse().ok())
        .expect("the segment's start");
    ticks as f64 / 10_000_000.0
}

/// `seconds` as ffmpeg's `-ss` takes it (`00:00:04.500`).
fn time_parameter(seconds: f64) -> String {
    let millis = (seconds * 1000.0).round() as u64;
    format!(
        "{:02}:{:02}:{:02}.{:03}",
        millis / 3_600_000,
        millis / 60_000 % 60,
        millis / 1000 % 60,
        millis % 1000
    )
}

/// The first line (the command) of each ffmpeg log of `f`.
fn logged_commands(f: &Fixture) -> String {
    let folder = f.data_path.parent().expect("data folder").join("log");
    let mut text = String::new();
    for entry in std::fs::read_dir(folder).expect("log folder") {
        let log = std::fs::read_to_string(entry.expect("entry").path()).unwrap_or_default();
        text.push_str(log.lines().next().unwrap_or_default());
        text.push('\n');
    }
    text
}

/// Syncs `fake`'s videos, plays video a with rustpiped's DASH segments
/// (6 s), and gives the server's HLS folder and its segments, and the
/// folder of rustpiped's segments (kept while it lives).
async fn open_dash_playback(
    f: &common::Fixture,
    fake: &Fake,
) -> (String, Vec<String>, tempfile::TempDir) {
    let [_, erin] = f.users;
    let segments = tempfile::tempdir().expect("a folder");
    make_dash_segments(segments.path());
    *fake.dash.lock().expect("dash") = Some(segments.path().to_owned());
    let library = link_and_sync(f, fake).await;
    let episodes = items(f, &library, "Episode").await;
    let a = episodes
        .iter()
        .find(|episode| episode["Name"] == "Video a")
        .and_then(|episode| episode["Id"].as_str())
        .expect("video a")
        .to_owned();

    let uri = format!("/Items/{a}/PlaybackInfo?UserId={erin}");
    let body = json!({"DeviceProfile": hls_profile(), "MaxStreamingBitrate": 3_000_000});
    let (status, answer) = common::post(f, "erin-token", &uri, &body).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let source = &json_body(&answer)["MediaSources"][0];
    assert_eq!(
        source["SupportsDirectPlay"], false,
        "the client cannot send the key: {source}"
    );
    assert_eq!(source["MediaStreams"][0]["Codec"], "h264", "{source}");
    assert_eq!(
        source["MediaStreams"][0]["Height"], 360,
        "the format within 3 Mbit/s"
    );
    assert_eq!(source["MediaStreams"][1]["Codec"], "aac", "{source}");
    assert!(
        !answer.contains("Key key") && !answer.contains("/x/dash/a.mpd?"),
        "the key stays on the server"
    );
    let transcoding = source["TranscodingUrl"]
        .as_str()
        .expect("served by the server")
        .to_owned();
    assert!(transcoding.contains("master.m3u8"), "{transcoding}");
    // The server's router takes paths in any case; this app does not.
    let transcoding = transcoding.replace("/videos/", "/Videos/");

    let folder = format!("/Videos/{a}/");
    let (status, master) = common::get(f, "erin-token", &transcoding).await;
    assert_eq!(status, StatusCode::OK, "{master}");
    assert!(
        master.contains("CODECS=\"avc1.64001E,"),
        "the copied video named by its profile and level, or players drop it: {master}"
    );
    let variants = playlist_lines(f, &transcoding).await;
    let main = format!("{folder}{}", variants[0]);
    let parts = playlist_lines(f, &main).await;
    assert!(parts.len() >= 3, "6 s of video: {parts:?}");
    (folder, parts, segments)
}

/// Plays a video through rustpiped's DASH; its first stream is dropped
/// (404) or, with `stalls`, ends (rustpiped's 502) after a segment.
async fn play_through_dash(pool: PgPool, stalls: bool) {
    let Some(f) = common::fixture_with_real_ffmpeg(pool).await else {
        return;
    };
    let fake = fake_rustpiped().await;
    fake.dash_stalls
        .store(usize::from(stalls), Ordering::Relaxed);
    let (folder, parts, _segments) = open_dash_playback(&f, &fake).await;
    for part in &parts[..3] {
        let uri = format!("{folder}{part}");
        assert_eq!(
            status_with(&f, &uri, Some("erin-token")).await,
            StatusCode::OK,
            "{uri}"
        );
    }
    let log = fake.dash_log.lock().expect("log").clone();
    assert!(
        !log.contains(&"refused".to_owned()),
        "always the key: {log:?}"
    );
    assert!(
        log.iter().any(|line| line.starts_with("gone S1")),
        "the first stream was dropped: {log:?}"
    );
    assert!(
        log.contains(&"S2 136 2".to_owned()) && log.contains(&"S2 140 2".to_owned()),
        "read on from a stream opened again: {log:?}"
    );
    let gone = log
        .iter()
        .find_map(|line| line.strip_prefix("gone S1 "))
        .expect("a refused segment");
    let (representation, _) = gone.split_once(' ').expect("representation and part");
    let retried = log
        .iter()
        .find(|line| line.starts_with(&format!("S2 {representation} ")))
        .expect("retried");
    assert_eq!(
        retried,
        &format!("S2 {gone}"),
        "the same segment from the new stream, by its sequence: {log:?}"
    );
    let manifests = log.iter().filter(|line| line.starts_with("mpd")).count();
    assert_eq!(
        manifests, 2,
        "one stream for the playback's requests, one after the drop: {log:?}"
    );
}

/// Video `a` of the library `library`, as `token` lists it.
async fn video_a(f: &Fixture, token: &str, library: &str) -> String {
    let uri = format!("/Items?ParentId={library}&Recursive=true&IncludeItemTypes=Episode");
    let (status, body) = common::get(f, token, &uri).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    json_body(&body)["Items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|episode| episode["Name"] == "Video a")
        .and_then(|episode| episode["Id"].as_str())
        .expect("video a")
        .to_owned()
}

/// Two users with keys of their own each read a video's detail with
/// their own key (a cache by video alone served the second the first's
/// detail, whose manifest only the first's key may read); unlinking
/// forgets what a user read.
#[foxden_test_database::test]
async fn each_user_reads_with_their_own_key(pool: PgPool) {
    let f = common::fixture(pool).await;
    let [admin, erin] = f.users;
    let fake = fake_rustpiped().await;
    let erins_library = link_and_sync(&f, &fake).await;
    let link = format!("/foxden/Users/{admin}/Rustpiped");
    let (status, body) = common::post(&f, "admin-token", &link, &json!({"ApiKey": "key2"})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let admins_library = json_body(&body)["LibraryId"]
        .as_str()
        .expect("library")
        .to_owned();
    let task = sync_task(&f).await;
    run_task(&f, &task).await;

    let erins = video_a(&f, "erin-token", &erins_library).await;
    let (status, _) = common::get(&f, "erin-token", &format!("/Users/{erin}/Items/{erins}")).await;
    assert_eq!(status, StatusCode::OK);
    let admins = video_a(&f, "admin-token", &admins_library).await;
    let (status, _) =
        common::get(&f, "admin-token", &format!("/Users/{admin}/Items/{admins}")).await;
    assert_eq!(status, StatusCode::OK);
    let keys = fake.detail_keys.lock().expect("keys").clone();
    assert_eq!(keys, ["Key key", "Key key2"], "each with their own");

    // Unlinked and linked again with a new key: nothing read with the
    // old one is kept.
    let link = format!("/foxden/Users/{erin}/Rustpiped");
    let (status, _) = common::send(&f, Method::DELETE, "erin-token", &link, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, body) = common::post(&f, "erin-token", &link, &json!({"ApiKey": "key3"})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let library = json_body(&body)["LibraryId"]
        .as_str()
        .expect("library")
        .to_owned();
    run_task(&f, &task).await;
    let erins = video_a(&f, "erin-token", &library).await;
    let (status, _) = common::get(&f, "erin-token", &format!("/Users/{erin}/Items/{erins}")).await;
    assert_eq!(status, StatusCode::OK);
    let keys = fake.detail_keys.lock().expect("keys").clone();
    assert_eq!(
        keys.last().map(String::as_str),
        Some("Key key3"),
        "{keys:?}"
    );
}

#[foxden_test_database::test]
async fn opened_videos_show_their_detail(pool: PgPool) {
    let f = common::fixture(pool).await;
    let [_, erin] = f.users;
    let fake = fake_rustpiped().await;
    let library = link_and_sync(&f, &fake).await;
    let episodes = items(&f, &library, "Episode").await;
    let a = episodes
        .iter()
        .find(|episode| episode["Name"] == "Video a")
        .and_then(|episode| episode["Id"].as_str())
        .expect("video a")
        .to_owned();

    let (status, body) = common::get(&f, "erin-token", &format!("/Users/{erin}/Items/{a}")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let opened = json_body(&body);
    assert_eq!(
        opened["Overview"], "Full text\nline two & more",
        "the full description, as text"
    );
    let chapters = opened["Chapters"].as_array().expect("chapters");
    assert_eq!(
        names_of_chapters(chapters),
        ["Intro", "Main"],
        "rustpiped's chapters"
    );
    assert_eq!(
        chapters[1]["StartPositionTicks"], 900_000_000_i64,
        "at 90 s"
    );
    assert_eq!(
        status_of(&f, &format!("/Items/{a}/Images/Chapter/0")).await,
        StatusCode::OK,
        "the chapter's picture, fetched"
    );

    let uri = format!("/Items/{a}/PlaybackInfo?UserId={erin}");
    let mut profile = hls_profile();
    profile["SubtitleProfiles"] = json!([{"Format": "vtt", "Method": "External"}]);
    let (status, answer) =
        common::post(&f, "erin-token", &uri, &json!({"DeviceProfile": profile})).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let subtitle = json_body(&answer)["MediaSources"][0]["MediaStreams"][2].clone();
    assert_eq!(subtitle["Type"], "Subtitle", "a subtitle track: {subtitle}");
    assert_eq!(subtitle["Language"], "en", "English");
    assert_eq!(subtitle["IsExternal"], true, "external");
    assert_eq!(subtitle["DeliveryMethod"], "External", "delivered apart");
    let delivery = subtitle["DeliveryUrl"]
        .as_str()
        .expect("delivery URL")
        .to_owned();
    assert!(
        delivery.starts_with("/Videos/"),
        "through this server: {delivery}"
    );
    let (status, track) = common::get(&f, "erin-token", &delivery).await;
    assert_eq!(status, StatusCode::OK, "{track}");
    assert!(track.contains("Hello"), "rustpiped's track: {track}");

    let task = sync_task(&f).await;
    run_task(&f, &task).await;
    let (_, body) = common::get(&f, "erin-token", &format!("/Items/{a}")).await;
    assert_eq!(
        json_body(&body)["Overview"],
        "Full text\nline two & more",
        "a sync keeps the full description"
    );
}

fn names_of_chapters(chapters: &[Value]) -> Vec<&str> {
    chapters
        .iter()
        .map(|chapter| chapter["Name"].as_str().expect("name"))
        .collect()
}

/// The id of the scheduled task with `key`.
async fn task_id(f: &Fixture, key: &str) -> String {
    let (status, body) = common::get(f, "admin-token", "/ScheduledTasks").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    json_body(&body)
        .as_array()
        .expect("tasks")
        .iter()
        .find(|task| task["Key"] == key)
        .and_then(|task| task["Id"].as_str())
        .expect("the task")
        .to_owned()
}

#[foxden_test_database::test]
async fn live_broadcasts_come_and_go(pool: PgPool) {
    let f = common::fixture(pool).await;
    let [_, erin] = f.users;
    let fake = fake_rustpiped().await;
    let library = link_and_sync(&f, &fake).await;
    let series = items(&f, &library, "Series").await;
    let streamer = series
        .iter()
        .find(|series| series["Name"] == "Streamer")
        .and_then(|series| series["Id"].as_str())
        .expect("the Twitch channel")
        .to_owned();
    assert!(
        items(&f, &streamer, "Episode").await.is_empty(),
        "offline: nothing"
    );

    let live_task = task_id(&f, "RustpipedLive").await;
    fake.live_now.store(true, Ordering::SeqCst);
    run_task(&f, &live_task).await;
    let episodes = items(&f, &streamer, "Episode").await;
    assert_eq!(names(&episodes), ["Live now!"], "the broadcast, while live");
    let live = episodes[0]["Id"].as_str().expect("id").to_owned();
    let uri = format!("/Items/{live}/PlaybackInfo?UserId={erin}");
    let (status, answer) = common::post(
        &f,
        "erin-token",
        &uri,
        &json!({"DeviceProfile": hls_profile()}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let source = &json_body(&answer)["MediaSources"][0];
    assert_eq!(
        source["Path"],
        format!("{}/x/hls/twitch/streamer.m3u8", fake.address),
        "the channel's live playlist, by its login: {source}"
    );
    assert_eq!(source["IsInfiniteStream"], true, "endless");
    assert!(source["RunTimeTicks"].is_null(), "no run time");
    assert_eq!(
        source["SupportsDirectPlay"], true,
        "played directly: {source}"
    );
    assert!(
        episodes[0]["ImageTags"]["Primary"].is_string(),
        "the live preview: {}",
        episodes[0]
    );

    // Ended, but rustpiped has not settled it yet: kept for now.
    *fake.broadcast_now.lock().expect("broadcast") = "live";
    fake.live_now.store(false, Ordering::SeqCst);
    run_task(&f, &live_task).await;
    assert_eq!(names(&items(&f, &streamer, "Episode").await), ["Live now!"]);

    // Saved, but the lookup fails: kept until rustpiped answers.
    *fake.broadcast_now.lock().expect("broadcast") = "vod";
    fake.lookup_fails.store(true, Ordering::SeqCst);
    let sync = sync_task(&f).await;
    run_task(&f, &sync).await;
    let episodes = items(&f, &streamer, "Episode").await;
    assert_eq!(episodes.len(), 1, "{episodes:?}");
    assert_eq!(
        episodes[0]["Id"],
        live.as_str(),
        "the broadcast's episode, not settled by a failed lookup"
    );
    fake.lookup_fails.store(false, Ordering::SeqCst);

    // Saved: the broadcast's episode becomes its VOD's.
    run_task(&f, &sync).await;
    let episodes = items(&f, &streamer, "Episode").await;
    assert_eq!(names(&episodes), ["Live now!"], "the saved broadcast");
    assert_ne!(episodes[0]["Id"], live.as_str(), "a VOD episode");
    assert_eq!(episodes[0]["RunTimeTicks"], 7200 * 10_000_000_i64);
    let vod = episodes[0]["Id"].as_str().expect("id").to_owned();
    let uri = format!("/Items/{vod}/PlaybackInfo?UserId={erin}");
    let (status, answer) = common::post(
        &f,
        "erin-token",
        &uri,
        &json!({"DeviceProfile": hls_profile()}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let source = &json_body(&answer)["MediaSources"][0];
    assert_eq!(
        source["Path"],
        format!("{}/x/hls/twitch/vod/2001.m3u8", fake.address),
        "the VOD's playlist: {source}"
    );
    assert_ne!(source["IsInfiniteStream"], true, "it ends");

    // A broadcast Twitch did not save leaves.
    *fake.broadcast_now.lock().expect("broadcast") = "ended";
    fake.live_now.store(true, Ordering::SeqCst);
    run_task(&f, &live_task).await;
    fake.live_now.store(false, Ordering::SeqCst);
    run_task(&f, &live_task).await;
    let episodes = items(&f, &streamer, "Episode").await;
    assert_eq!(episodes.len(), 1, "only the VOD: {episodes:?}");
    assert_eq!(episodes[0]["Id"], vod.as_str());
}

#[foxden_test_database::test]
async fn a_new_twitch_channel_brings_its_recent_vods(pool: PgPool) {
    let f = common::fixture(pool).await;
    let fake = fake_rustpiped().await;
    fake.saved_vods.store(true, Ordering::SeqCst);
    let library = link_and_sync(&f, &fake).await;
    let series = items(&f, &library, "Series").await;
    let streamer = series
        .iter()
        .find(|series| series["Name"] == "Streamer")
        .and_then(|series| series["Id"].as_str())
        .expect("the Twitch channel")
        .to_owned();
    let episodes = items(&f, &streamer, "Episode").await;
    assert_eq!(
        names(&episodes),
        ["Last week"],
        "not the expired one, nor one older than 90 days"
    );
    assert_eq!(episodes[0]["RunTimeTicks"], 3600 * 10_000_000_i64);
    let reads = fake.vod_list_reads.load(Ordering::SeqCst);
    assert_eq!(
        reads, 2,
        "both pages, once: the link's sync and the task's are one turn"
    );

    let task = sync_task(&f).await;
    run_task(&f, &task).await;
    assert_eq!(
        fake.vod_list_reads.load(Ordering::SeqCst),
        reads,
        "read once per channel"
    );
    assert_eq!(names(&items(&f, &streamer, "Episode").await), ["Last week"]);
}

fn now_ms() -> i64 {
    let since_epoch = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("after 1970");
    i64::try_from(since_epoch.as_millis()).expect("in range")
}

/// Waits until `fake`'s history received `line`.
async fn history_received(fake: &Fake, line: &str) {
    for _ in 0..100 {
        if fake
            .history_log
            .lock()
            .expect("log")
            .iter()
            .any(|sent| sent == line)
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let sent = fake.history_log.lock().expect("log").clone();
    panic!("the history did not receive {line:?}: {sent:?}");
}

#[foxden_test_database::test]
async fn positions_follow_the_user_through_rustpiped(pool: PgPool) {
    let f = common::fixture(pool).await;
    let [_, erin] = f.users;
    let fake = fake_rustpiped().await;
    let library = link_and_sync(&f, &fake).await;
    let episodes = items(&f, &library, "Episode").await;
    let id_of = |name: &str| {
        episodes
            .iter()
            .find(|episode| episode["Name"] == name)
            .and_then(|episode| episode["Id"].as_str())
            .expect("the episode")
            .to_owned()
    };
    let (a, b, c) = (id_of("Video a"), id_of("Video b"), id_of("Video c"));

    let (_, body) = common::get(&f, "erin-token", &format!("/Items/{b}")).await;
    assert_eq!(
        json_body(&body)["UserData"]["PlaybackPositionTicks"],
        300_000_000_i64,
        "the sync brought rustpiped's position (30 s of 61.5)"
    );

    let stop = json!({"ItemId": a, "PositionTicks": 200_000_000_i64});
    let (status, _) =
        common::post(&f, "erin-token", "/Sessions/Playing", &json!({"ItemId": a})).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = common::post(&f, "erin-token", "/Sessions/Playing/Stopped", &stop).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    // 20 s of a 61.5 s video: played, as Jellyfin keeps no resume
    // point in items under 5 minutes; rustpiped hears the end.
    history_received(&fake, "POST a 61").await;

    let (status, _) = common::post(
        &f,
        "erin-token",
        &format!("/UserPlayedItems/{c}"),
        &json!(null),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    history_received(&fake, "POST c 61").await;
    let (status, _) = common::send(
        &f,
        Method::DELETE,
        "erin-token",
        &format!("/UserPlayedItems/{c}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    history_received(&fake, "DELETE c").await;

    // Another device moved on in video a; opening it here resumes there.
    tokio::time::sleep(Duration::from_millis(5)).await;
    fake.history.lock().expect("history").push(json!({
        "service": "youtube", "id": "a", "position": 45, "watchedAt": now_ms() + 1000
    }));
    let (status, body) = common::get(&f, "erin-token", &format!("/Users/{erin}/Items/{a}")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        json_body(&body)["UserData"]["PlaybackPositionTicks"],
        450_000_000_i64,
        "the newer position from the other device"
    );
}

#[foxden_test_database::test]
async fn a_users_own_library_stays_theirs(pool: PgPool) {
    let f = common::fixture(pool).await;
    let [_, erin] = f.users;
    let fake = fake_rustpiped().await;
    let library = link_and_sync(&f, &fake).await;
    let episodes = items(&f, &library, "Episode").await;
    let video = episodes[0]["Id"].as_str().expect("an episode");

    // Every folder, as the administrator: the Collections library too.
    sqlx::query(
        "UPDATE users SET enable_collection_management = true, enable_all_folders = true \
         WHERE id = $1",
    )
    .bind(erin)
    .execute(f.database.pool())
    .await
    .expect("grants");
    let (status, body) = common::post(
        &f,
        "erin-token",
        &format!("/Collections?name=Later&ids={video}"),
        &json!(null),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, body) = common::get(
        &f,
        "key-token",
        "/Items?Recursive=true&IncludeItemTypes=Episode",
    )
    .await;
    assert!(
        !body.contains("Video a"),
        "an API key lists no user's own library: {body}"
    );
    let collections = "/Items?Recursive=true&IncludeItemTypes=BoxSet";
    let (_, body) = common::get(&f, "erin-token", collections).await;
    assert!(body.contains("Later"), "the owner sees it: {body}");
    for token in ["admin-token", "key-token"] {
        let (_, body) = common::get(&f, token, collections).await;
        assert!(
            !body.contains("Later"),
            "{token}: a collection of another user's videos alone: {body}"
        );
    }

    let options = json!({"Id": library, "LibraryOptions": {"EnableRealtimeMonitor": true}});
    let (status, _) = common::post(
        &f,
        "admin-token",
        "/Library/VirtualFolders/LibraryOptions",
        &options,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "not a folder to manage, also by id"
    );
}

#[foxden_test_database::test]
async fn flags_learned_later_rate_or_drop_videos(pool: PgPool) {
    let f = common::fixture(pool).await;
    let fake = fake_rustpiped().await;
    fake.fresh.store(true, Ordering::SeqCst);
    let library = link_and_sync(&f, &fake).await;
    let fresh = |episodes: &[Value]| -> Vec<(String, Value)> {
        let mut fresh: Vec<(String, Value)> = episodes
            .iter()
            .filter(|episode| {
                matches!(episode["Name"].as_str(), Some("Video adult" | "Video club"))
            })
            .map(|episode| {
                (
                    episode["Name"].as_str().unwrap_or_default().to_owned(),
                    episode["OfficialRating"].clone(),
                )
            })
            .collect();
        fresh.sort_by(|left, right| left.0.cmp(&right.0));
        fresh
    };
    let episodes = items(&f, &library, "Episode").await;
    assert_eq!(
        fresh(&episodes),
        [
            ("Video adult".to_owned(), Value::Null),
            ("Video club".to_owned(), Value::Null)
        ],
        "flags not known yet"
    );

    fake.flags_learned.store(true, Ordering::SeqCst);
    let task = sync_task(&f).await;
    run_task(&f, &task).await;
    let episodes = items(&f, &library, "Episode").await;
    assert_eq!(
        fresh(&episodes),
        [("Video adult".to_owned(), json!("18"))],
        "rated for adults; members-only dropped"
    );
    let uri = format!(
        "/Items?ParentId={library}&Recursive=true&IncludeItemTypes=Episode&MaxOfficialRating=12&IsMissing=false"
    );
    let (status, body) = common::get(&f, "erin-token", &uri).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let rated = json_body(&body);
    assert!(
        rated["Items"]
            .as_array()
            .expect("items")
            .iter()
            .all(|item| item["Name"] != "Video adult"),
        "a limit of 12 hides it: {rated}"
    );
}

#[foxden_test_database::test]
async fn a_youtube_stream_plays_live_then_as_its_recording(pool: PgPool) {
    let f = common::fixture(pool).await;
    let [_, erin] = f.users;
    let fake = fake_rustpiped().await;
    let library = link_and_sync(&f, &fake).await;
    let series = items(&f, &library, "Series").await;
    let first = series[0]["Id"].as_str().expect("id").to_owned();
    let live_task = task_id(&f, "RustpipedLive").await;
    let stream = |episodes: Vec<Value>| {
        episodes
            .into_iter()
            .find(|episode| episode["Name"] == "Stream")
    };
    let source_of = |id: String| {
        let f = &f;
        async move {
            let uri = format!("/Items/{id}/PlaybackInfo?UserId={erin}");
            let (status, answer) = common::post(
                f,
                "erin-token",
                &uri,
                &json!({"DeviceProfile": hls_profile()}),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{answer}");
            json_body(&answer)["MediaSources"][0].clone()
        }
    };

    fake.youtube_live.store(true, Ordering::SeqCst);
    run_task(&f, &live_task).await;
    let live = stream(items(&f, &first, "Episode").await).expect("the stream, from the live list");
    assert!(
        live["RunTimeTicks"].is_null(),
        "no run time while live: {live}"
    );
    let id = live["Id"].as_str().expect("id").to_owned();
    let source = source_of(id.clone()).await;
    assert!(
        source["Path"]
            .as_str()
            .is_some_and(|path| path.starts_with(&format!("{}/x/hls/stream.m3u8", fake.address))),
        "the video's playlist: {source}"
    );
    assert_eq!(source["IsInfiniteStream"], true, "endless: {source}");

    fake.youtube_live.store(false, Ordering::SeqCst);
    run_task(&f, &live_task).await;
    let recording = items(&f, &first, "Episode")
        .await
        .into_iter()
        .find(|episode| episode["Id"] == id.as_str())
        .expect("the same item, now the recording");
    assert_eq!(recording["Name"], "Video stream", "the recording's title");
    assert_eq!(recording["RunTimeTicks"], 5400 * 10_000_000_i64);
    // The cached live playlist must not linger for the recording.
    let source = source_of(id).await;
    assert_eq!(source["RunTimeTicks"], 5400 * 10_000_000_i64, "{source}");
}

/// A video's sound alone (the web player's audio-only mode, P37.1):
/// only the audio representation is read from rustpiped.
#[foxden_test_database::test]
async fn a_videos_sound_alone_reads_no_video(pool: PgPool) {
    let Some(f) = common::fixture_with_real_ffmpeg(pool).await else {
        return;
    };
    let fake = fake_rustpiped().await;
    let segments = tempfile::tempdir().expect("a folder");
    make_dash_segments(segments.path());
    *fake.dash.lock().expect("dash") = Some(segments.path().to_owned());
    let library = link_and_sync(&f, &fake).await;
    let episodes = items(&f, &library, "Episode").await;
    let a = episodes
        .iter()
        .find(|episode| episode["Name"] == "Video a")
        .and_then(|episode| episode["Id"].as_str())
        .expect("video a")
        .to_owned();
    let query = "container=opus,mp3,aac&deviceId=d&maxAudioChannels=2&audioCodec=aac\
                 &transcodingContainer=ts&transcodingProtocol=hls";
    let lines = playlist_lines(&f, &format!("/Audio/{a}/universal?{query}")).await;
    let variant = lines
        .iter()
        .find(|line| line.starts_with("main.m3u8"))
        .expect("a variant");
    let lines = playlist_lines(&f, &format!("/Audio/{a}/{variant}")).await;
    let segment = lines
        .iter()
        .find(|line| line.starts_with("hls1/"))
        .expect("a segment");
    let uri = format!("/Audio/{a}/{segment}");
    assert_eq!(
        status_with(&f, &uri, Some("erin-token")).await,
        StatusCode::OK,
        "{uri}"
    );
    let log = fake.dash_log.lock().expect("log").clone();
    assert!(
        log.iter().any(|line| line.ends_with(" 140 init")),
        "the audio is read: {log:?}"
    );
    assert!(
        !log.iter().any(|line| line.contains(" 136 ")),
        "the video is not: {log:?}"
    );
}
