//! `MediaSources`, `MediaStreams` and `Chapters` in item DTOs, from the
//! stored streams.

use crate::common;

use axum::body::Body;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use chrono::DateTime;
use chrono::Utc;
use foxden_core::Chapter;
use foxden_core::ChapterImage;
use foxden_core::FileData;
use foxden_core::MediaAttachment;
use foxden_core::MediaStream;
use foxden_core::MediaStreamType;
use foxden_core::MediaType;
use foxden_db::ItemMedia;
use foxden_model::generated::objects::BaseItemDto;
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

/// Heat as a probed file: h264, German and English audio, an external
/// subtitle, two chapters and a font.
async fn probed_heat(f: &Fixture) {
    let mut heat = f.heat.clone();
    heat.media_type = Some(MediaType::Video);
    heat.file = Some(FileData {
        size: Some(1_000),
        container: Some("webm,mkv".to_owned()),
        total_bitrate: Some(5_000_000),
        has_subtitles: true,
        ..FileData::default()
    });
    f.database.items().save(&heat).await.expect("heat");
    let mut video = stream(0, MediaStreamType::Video, "h264");
    video.video.width = Some(1920);
    video.video.height = Some(1080);
    let mut german = stream(1, MediaStreamType::Audio, "ac3");
    german.language = Some("ger".to_owned());
    german.audio.channels = Some(6);
    german.flags.is_default = true;
    let mut english = stream(2, MediaStreamType::Audio, "aac");
    english.language = Some("eng".to_owned());
    let mut subtitle = stream(3, MediaStreamType::Subtitle, "subrip");
    subtitle.language = Some("eng".to_owned());
    subtitle.is_external = true;
    subtitle.path = Some("/movies/Heat.en.srt".to_owned());
    let media = ItemMedia {
        item: heat.id,
        streams: vec![video, german, english, subtitle],
        chapters: vec![Chapter {
            start_position_ticks: 0,
            name: Some("Opening".to_owned()),
            image: None,
        }],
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

/// The single-item DTO (every field, as Jellyfin's `GetItem` gives).
async fn heat_dto(f: &Fixture) -> Value {
    let uri = format!("/Items/{}", f.heat.id);
    let (status, body) = common::get(f, "admin-token", &uri).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    serde_json::from_str::<BaseItemDto>(&body).expect("the wire model");
    serde_json::from_str(&body).expect("JSON")
}

#[foxden_test_database::test]
async fn media_fields(pool: PgPool) {
    let f = common::fixture(pool).await;
    probed_heat(&f).await;
    let dto = heat_dto(&f).await;
    assert_eq!(dto["HasSubtitles"], true);
    let source = &dto["MediaSources"][0];
    let id = f.heat.id.as_uuid().simple().to_string();
    assert_eq!(source["Id"], id);
    assert_eq!(source["Name"], "Heat");
    assert_eq!(source["Type"], "Default");
    assert_eq!(source["Protocol"], "File");
    assert_eq!(source["Container"], "mkv", "the file's extension");
    assert_eq!(source["Bitrate"], 5_000_000);
    assert_eq!(source["SupportsProbing"], true);
    assert_eq!(source["Formats"], json!([]));
    assert_eq!(source["RequiredHttpHeaders"], json!({}));
    assert_eq!(source["MediaAttachments"][0]["FileName"], "font.ttf");
    assert!(source["ETag"].is_string());
    assert_eq!(source["DefaultAudioStreamIndex"], 1, "the default track");
    let streams = &dto["MediaStreams"];
    assert_eq!(streams, &source["MediaStreams"]);
    assert_eq!(streams[1]["Language"], "deu", "ISO 639-2/T");
    assert_eq!(
        streams[1]["DisplayTitle"],
        "German - Dolby Digital - 6 ch - Default"
    );
    assert_eq!(streams[0]["DisplayTitle"], "1080p H264 SDR");
    assert_eq!(streams[0]["VideoRange"], "SDR");
    assert_eq!(streams[3]["IsTextSubtitleStream"], true);
    assert_eq!(streams[3]["LocalizedForced"], "Forced");
    assert_eq!(streams[3]["DisplayTitle"], "English - SUBRIP - External");
    assert_eq!(dto["Chapters"][0]["Name"], "Opening");
    assert_eq!(
        dto["Chapters"][0]["ImageDateModified"],
        "0001-01-01T00:00:00.0000000Z"
    );
    let uri = format!("/Items?ids={}&fields=Genres", f.heat.id);
    let (status, body) = common::get(&f, "admin-token", &uri).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let page: Value = serde_json::from_str(&body).expect("JSON");
    let plain = &page["Items"][0];
    assert_eq!(plain["Name"], "Heat");
    for absent in ["MediaSources", "MediaStreams", "Chapters"] {
        assert!(plain.get(absent).is_none(), "{absent} only when asked");
    }
    let uri = format!("/Items?ids={}&fields=MediaStreams", f.heat.id);
    let (_, body) = common::get(&f, "admin-token", &uri).await;
    let page: Value = serde_json::from_str(&body).expect("JSON");
    assert_eq!(&page["Items"][0]["MediaStreams"], streams, "lists too");
}

#[foxden_test_database::test]
async fn user_preferences_pick_tracks(pool: PgPool) {
    let f = common::fixture(pool).await;
    probed_heat(&f).await;
    let [admin, _] = f.users;
    sqlx::query(
        "UPDATE users SET audio_language_preference = 'eng', play_default_audio_track = false,
             subtitle_mode = 'Always',
             subtitle_language_preference = 'eng' WHERE id = $1",
    )
    .bind(admin)
    .execute(f.database.pool())
    .await
    .expect("preferences");
    let dto = heat_dto(&f).await;
    let source = &dto["MediaSources"][0];
    assert_eq!(source["DefaultAudioStreamIndex"], 2, "English audio");
    assert_eq!(source["DefaultSubtitleStreamIndex"], 3);
    assert!(
        source["MediaStreams"][3]["Score"].is_number(),
        "scored subtitle"
    );
}

#[foxden_test_database::test]
async fn chapter_pictures(pool: PgPool) {
    let f = common::fixture(pool).await;
    probed_heat(&f).await;
    let folder = tempfile::tempdir().expect("temp dir");
    let picture = folder.path().join("0.jpg");
    image::RgbImage::new(64, 36)
        .save(&picture)
        .expect("a picture is written");
    let written = DateTime::parse_from_rfc3339("2024-05-01T10:00:00Z")
        .expect("a time")
        .with_timezone(&Utc);
    let chapters = [Chapter {
        start_position_ticks: 0,
        name: Some("Opening".to_owned()),
        image: Some(ChapterImage {
            path: picture.to_string_lossy().into_owned(),
            date_modified: written,
        }),
    }];
    f.database
        .items()
        .save_chapter_images(f.heat.id, &chapters)
        .await
        .expect("saved");

    let dto = heat_dto(&f).await;
    let chapter = &dto["Chapters"][0];
    assert_eq!(chapter["ImagePath"], picture.to_string_lossy().as_ref());
    assert_eq!(chapter["ImageDateModified"], "2024-05-01T10:00:00.0000000Z");
    let path = f.heat.path.as_deref().expect("a path");
    let ticks = foxden_core::dotnet_date::ticks(written);
    let tag = foxden_core::md5_guid(&format!("{path}{ticks}"))
        .simple()
        .to_string();
    assert_eq!(chapter["ImageTag"], tag, "Jellyfin's tag");

    let uri = format!("/Items/{}/Images/Chapter/0", f.heat.id);
    let request = Request::builder()
        .uri(&uri)
        .header(header::AUTHORIZATION, "MediaBrowser Token=\"admin-token\"")
        .body(Body::empty())
        .expect("request");
    let response = f.app.clone().oneshot(request).await.expect("infallible");
    assert_eq!(response.status(), StatusCode::OK, "served");
    assert_eq!(response.headers()[header::CONTENT_TYPE], "image/jpeg");
    let uri = format!("/Items/{}/Images/Chapter/1", f.heat.id);
    let (status, _) = common::get(&f, "admin-token", &uri).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "no such chapter");
}

/// A user's defaults for a library (P23.8n) come before their own
/// settings; only they or an administrator may set them.
#[foxden_test_database::test]
async fn library_defaults_pick_tracks(pool: PgPool) {
    let f = common::fixture(pool).await;
    probed_heat(&f).await;
    let [admin, _] = f.users;
    sqlx::query(
        "UPDATE users SET audio_language_preference = 'eng', play_default_audio_track = false,
             subtitle_mode = 'Always', subtitle_language_preference = 'eng' WHERE id = $1",
    )
    .bind(admin)
    .execute(f.database.pool())
    .await
    .expect("preferences");
    let base = format!("/foxden/Users/{}/LibraryTrackDefaults", admin.simple());
    let movies = format!("{base}/{}", f.movies.id);
    let body = json!({"AudioLanguage": "ger", "SubtitleMode": "None"});
    let (status, answer) = common::post(&f, "admin-token", &movies, &body).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{answer}");
    let source = &heat_dto(&f).await["MediaSources"][0];
    assert_eq!(source["DefaultAudioStreamIndex"], 1, "the library's German");
    assert!(
        source["DefaultSubtitleStreamIndex"].is_null(),
        "no subtitles: {source}"
    );
    let (_, listed) = common::get(&f, "admin-token", &base).await;
    let listed: Value = serde_json::from_str(&listed).expect("JSON");
    assert_eq!(listed[0]["AudioLanguage"], "ger");
    assert_eq!(listed[0]["SubtitleMode"], "None");
    assert!(listed[0].get("SubtitleLanguage").is_none(), "the user's");
    for (uri, body, token, expected) in [
        (
            &movies,
            json!({"SubtitleMode": "Sometimes"}),
            "admin-token",
            StatusCode::BAD_REQUEST,
        ),
        (
            &movies,
            json!({"AudioLanguage": "e n"}),
            "admin-token",
            StatusCode::BAD_REQUEST,
        ),
        (
            &movies,
            json!({"AudioLanguage": "eng"}),
            "erin-token",
            StatusCode::FORBIDDEN,
        ),
        (
            &format!("{base}/{}", f.heat.id),
            json!({"AudioLanguage": "eng"}),
            "admin-token",
            StatusCode::BAD_REQUEST,
        ),
    ] {
        let (status, answer) = common::post(&f, token, uri, &body).await;
        assert_eq!(status, expected, "{uri} {body}: {answer}");
    }
    let (status, _) = common::post(&f, "admin-token", &movies, &json!({})).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let source = &heat_dto(&f).await["MediaSources"][0];
    assert_eq!(
        source["DefaultAudioStreamIndex"], 2,
        "the user's English again"
    );
    let (_, listed) = common::get(&f, "admin-token", &base).await;
    assert_eq!(listed, "[]");
}
