//! `GET /Audio/{itemId}/Lyrics` and `HasLyrics` (Phase 22).

use jf_core::AudioData;
use jf_core::Item;
use jf_core::ItemKind;
use jf_core::LibraryType;
use jf_core::MediaStream;
use jf_core::MediaStreamType;
use jf_core::MediaType;
use jf_db::ItemMedia;
use serde_json::Value;
use sqlx::PgPool;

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

#[jf_test_database::test]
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

#[jf_test_database::test]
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

#[jf_test_database::test]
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
