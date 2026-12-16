//! `GET /Audio/{itemId}/Lyrics` and `HasLyrics` (Phase 22).

use axum::body::Body;
use axum::http::Method;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use foxden_core::AudioData;
use foxden_core::FileData;
use foxden_core::Item;
use foxden_core::ItemKind;
use foxden_core::LibraryType;
use foxden_core::MediaStream;
use foxden_core::MediaStreamType;
use foxden_core::MediaType;
use foxden_db::ItemMedia;
use serde_json::Value;
use sqlx::PgPool;
use tower::ServiceExt;

use crate::common;
use crate::common::Fixture;

const SECOND: i64 = 10_000_000;

/// A track in a new music library, its lyrics stream at `lyrics` (none
/// when `None`).
async fn track(f: &Fixture, name: &str, lyrics: Option<&std::path::Path>) -> Item {
    std::fs::create_dir_all(&f.data_path).expect("data folder");
    let music = common::add_library(f, "Music", LibraryType::Music).await;
    let path = format!("/music/{name}.flac");
    let mut song = common::item(ItemKind::Audio, &path, name, Some(&music));
    song.is_folder = false;
    song.media_type = Some(MediaType::Audio);
    song.audio = Some(AudioData::default());
    song.file = Some(FileData {
        sidecar_files: lyrics
            .map(|lyrics| vec![lyrics.to_string_lossy().into_owned()])
            .unwrap_or_default(),
        ..FileData::default()
    });
    common::save_under(f, &song, &music).await;
    let mut media = ItemMedia::new(song.id);
    media
        .streams
        .push(MediaStream::new(0, MediaStreamType::Audio));
    if let Some(lyrics) = lyrics {
        let mut stream = MediaStream::new(1, MediaStreamType::Lyric);
        stream.path = Some(lyrics.to_string_lossy().into_owned());
        media.streams.push(stream);
    }
    f.database
        .items()
        .save_media(&[&media])
        .await
        .expect("saved");
    song
}

async fn has_lyrics(f: &Fixture, song: &Item) -> Value {
    let uri = format!("/Users/{}/Items/{}", f.users[0], song.id);
    let (status, body) = common::get(f, "admin-token", &uri).await;
    assert_eq!(status, 200, "{body}");
    let item: Value = serde_json::from_str(&body).expect("json");
    item["HasLyrics"].clone()
}

#[foxden_test_database::test]
async fn synchronized_lyrics_with_their_cues(pool: PgPool) {
    let f = common::fixture(pool).await;
    std::fs::create_dir_all(&f.data_path).expect("data folder");
    let file = f.data_path.join("Song.lrc");
    std::fs::write(
        &file,
        "\u{feff}[ti:Song]\n[00:01.00]<00:01.00>Hel<00:01.50>lo\n[00:03.00]Plain line\n",
    )
    .expect("write");
    let song = track(&f, "Song", Some(&file)).await;
    assert_eq!(has_lyrics(&f, &song).await, true);
    let (status, body) =
        common::get(&f, "admin-token", &format!("/Audio/{}/Lyrics", song.id)).await;
    assert_eq!(status, 200, "{body}");
    let lyrics: Value = serde_json::from_str(&body).expect("json");
    assert_eq!(
        lyrics,
        serde_json::json!({
            "Metadata": {},
            "Lyrics": [
                {"Text": "Hello", "Start": SECOND, "Cues": [
                    {"Position": 0, "EndPosition": 3, "Start": SECOND, "End": 15 * SECOND / 10},
                    {"Position": 3, "EndPosition": 5, "Start": 15 * SECOND / 10, "End": 3 * SECOND}
                ]},
                {"Text": "Plain line", "Start": 3 * SECOND, "Cues": []}
            ]
        })
    );
}

#[foxden_test_database::test]
async fn plain_lyrics_have_no_times(pool: PgPool) {
    let f = common::fixture(pool).await;
    std::fs::create_dir_all(&f.data_path).expect("data folder");
    let file = f.data_path.join("Song.en.txt");
    std::fs::write(&file, "One\r\nTwo").expect("write");
    let song = track(&f, "Song", Some(&file)).await;
    let (status, body) =
        common::get(&f, "admin-token", &format!("/Audio/{}/Lyrics", song.id)).await;
    assert_eq!(status, 200, "{body}");
    let lyrics: Value = serde_json::from_str(&body).expect("json");
    assert_eq!(
        lyrics["Lyrics"],
        serde_json::json!([{"Text": "One"}, {"Text": "Two"}]),
        "no Start: jellyfin-web shows them unsynced"
    );
}

#[foxden_test_database::test]
async fn no_lyrics_is_not_found(pool: PgPool) {
    let f = common::fixture(pool).await;
    let song = track(&f, "Song", None).await;
    assert_eq!(has_lyrics(&f, &song).await, false, "every track says");
    let (status, _) = common::get(&f, "admin-token", &format!("/Audio/{}/Lyrics", song.id)).await;
    assert_eq!(status, 404);
    let gone = f.data_path.join("Gone.lrc");
    let missing = track(&f, "Missing", Some(&gone)).await;
    let (status, _) =
        common::get(&f, "admin-token", &format!("/Audio/{}/Lyrics", missing.id)).await;
    assert_eq!(status, 404, "a file gone since the scan");
    let uri = format!("/Audio/{}/Lyrics", f.heat.id);
    let (status, _) = common::get(&f, "admin-token", &uri).await;
    assert_eq!(status, 404, "not a track");
    let movie = has_lyrics(&f, &f.heat).await;
    assert!(movie.is_null(), "only tracks say: {movie}");
}

/// Posts `body` as plain text.
async fn post_text(f: &Fixture, token: &str, uri: &str, body: &str) -> (StatusCode, String) {
    let request = Request::builder()
        .method(Method::POST)
        .uri(uri)
        .header(
            header::AUTHORIZATION,
            format!("MediaBrowser Token=\"{token}\""),
        )
        .header(header::CONTENT_TYPE, "text/plain")
        .body(Body::from(body.to_owned()))
        .expect("request");
    let response = f.app.clone().oneshot(request).await.expect("response");
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

async fn stored(f: &Fixture, song: &Item) -> (Item, Vec<MediaStream>) {
    let item = f
        .database
        .items()
        .get(song.id)
        .await
        .expect("reads")
        .expect("stored");
    let mut media = f
        .database
        .items()
        .media_of(&[song.id])
        .await
        .expect("reads");
    let streams = media
        .remove(&song.id)
        .map(|media| media.streams)
        .unwrap_or_default();
    (item, streams)
}

#[foxden_test_database::test]
async fn uploads_replace_a_tracks_lyrics(pool: PgPool) {
    let f = common::fixture(pool).await;
    let media_folder = f.data_path.join("media");
    std::fs::create_dir_all(&media_folder).expect("folder");
    let own = media_folder.join("Song.txt");
    std::fs::write(&own, "Old words").expect("write");
    let song = track(&f, "Song", Some(&own)).await;
    let uri = format!("/Audio/{}/Lyrics?fileName=new.LRC", song.id);
    let (status, _) = post_text(&f, "erin-token", &uri, "[00:01.00]New").await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "no lyric management (API keys have it)"
    );

    let (status, body) = post_text(&f, "key-token", &uri, "[00:01.00]New").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let answer: Value = serde_json::from_str(&body).expect("json");
    assert_eq!(answer["Lyrics"][0]["Text"], "New");
    let (item, streams) = stored(&f, &song).await;
    let metadata = f.state.environment.paths.metadata_dir();
    let saved = foxden_core::ServerPaths::item_metadata_dir(&metadata, song.id).join("Song.lrc");
    let saved = saved.to_string_lossy().into_owned();
    let file = item.file.expect("file");
    assert_eq!(file.sidecar_files, std::slice::from_ref(&saved));
    assert_eq!(
        file.hidden_sidecars,
        [own.to_string_lossy().into_owned()],
        "the media folder's hidden"
    );
    assert!(own.exists(), "and left in place");
    assert_eq!(
        std::fs::read_to_string(&saved).expect("saved"),
        "[00:01.00]New"
    );
    let lyric: Vec<(i32, Option<&str>)> = streams
        .iter()
        .filter(|stream| stream.kind == MediaStreamType::Lyric)
        .map(|stream| (stream.index, stream.path.as_deref()))
        .collect();
    assert_eq!(
        lyric,
        [(1, Some(saved.as_str()))],
        "one lyrics stream, the upload"
    );
    let (status, body) =
        common::get(&f, "admin-token", &format!("/Audio/{}/Lyrics", song.id)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("\"New\""), "{body}");

    let (status, _) = common::send(
        &f,
        Method::DELETE,
        "key-token",
        &format!("/Audio/{}/Lyrics", song.id),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (item, streams) = stored(&f, &song).await;
    assert!(!std::path::Path::new(&saved).exists(), "the upload deleted");
    let file = item.file.expect("file");
    assert!(file.sidecar_files.is_empty());
    assert!(
        file.hidden_sidecars.contains(&saved),
        "and kept from the tags"
    );
    assert!(
        streams
            .iter()
            .all(|stream| stream.kind != MediaStreamType::Lyric)
    );
    assert_eq!(has_lyrics(&f, &song).await, false);
    let (status, _) = common::get(&f, "admin-token", &format!("/Audio/{}/Lyrics", song.id)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[foxden_test_database::test]
async fn bad_uploads_are_refused(pool: PgPool) {
    let f = common::fixture(pool).await;
    let song = track(&f, "Song", None).await;
    let lyrics = |name: &str| format!("/Audio/{}/Lyrics?fileName={name}", song.id);
    let (status, body) = post_text(&f, "key-token", &lyrics("a.lrc"), "").await;
    assert_eq!(
        (status, body.as_str()),
        (StatusCode::BAD_REQUEST, "\"No lyrics uploaded\"")
    );
    let (status, body) = post_text(&f, "key-token", &lyrics("lyrics"), "Words").await;
    assert_eq!(
        (status, body.as_str()),
        (
            StatusCode::BAD_REQUEST,
            "\"Extension is required on filename\""
        )
    );
    let (status, _) = post_text(&f, "key-token", &lyrics("a.srt"), "Words").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "no parser reads it");
    let uri = format!("/Audio/{}/Lyrics", song.id);
    let (status, _) = post_text(&f, "key-token", &uri, "Words").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "fileName is required");
    let (_, streams) = stored(&f, &song).await;
    assert!(
        streams
            .iter()
            .all(|stream| stream.kind != MediaStreamType::Lyric)
    );
}
