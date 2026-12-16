//! Stored streams, chapters and attachments (`ItemRepository::save_media`,
//! `media_of`).

use chrono::DateTime;
use chrono::Utc;
use foxden_core::AudioData;
use foxden_core::Chapter;
use foxden_core::ChapterImage;
use foxden_core::DolbyVisionConfig;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::MediaAttachment;
use foxden_core::MediaStream;
use foxden_core::MediaStreamType;
use foxden_core::PathCase;
use foxden_db::Database;
use foxden_db::ItemMedia;
use sqlx::PgPool;

fn movie(path: &str) -> Item {
    let id = ItemId::from_key(ItemKind::Movie, path, "/config", PathCase::Sensitive)
        .expect("movies have a type");
    Item::new(id, ItemKind::Movie, "Heat")
}

/// Every stream field set.
fn video_stream() -> MediaStream {
    let mut stream = MediaStream::new(0, MediaStreamType::Video);
    stream.codec = Some("hevc".to_owned());
    stream.codec_tag = Some("dvh1".to_owned());
    stream.profile = Some("Main 10".to_owned());
    stream.level = Some(153.0);
    stream.language = Some("eng".to_owned());
    stream.title = Some("Main".to_owned());
    stream.comment = Some("comment".to_owned());
    stream.time_base = Some("1/24000".to_owned());
    stream.codec_time_base = Some("1001/48000".to_owned());
    stream.bit_rate = Some(15_000_000);
    stream.bit_depth = Some(10);
    stream.flags.is_default = true;
    stream.flags.is_hearing_impaired = true;
    let video = &mut stream.video;
    video.width = Some(3840);
    video.height = Some(2160);
    video.aspect_ratio = Some("16:9".to_owned());
    video.is_anamorphic = Some(false);
    video.is_interlaced = true;
    video.average_frame_rate = Some(23.976);
    video.real_frame_rate = Some(23.976_025);
    video.pixel_format = Some("yuv420p10le".to_owned());
    video.ref_frames = Some(1);
    video.is_avc = Some(false);
    video.nal_length_size = Some("4".to_owned());
    video.color_range = Some("tv".to_owned());
    video.color_space = Some("bt2020nc".to_owned());
    video.color_transfer = Some("smpte2084".to_owned());
    video.color_primaries = Some("bt2020".to_owned());
    video.rotation = Some(90);
    video.hdr10_plus_present = Some(true);
    video.dolby_vision = Some(DolbyVisionConfig {
        version_major: 1,
        version_minor: 0,
        profile: 8,
        level: 6,
        rpu_present: 1,
        el_present: 0,
        bl_present: 1,
        bl_signal_compatibility_id: 1,
    });
    stream
}

fn media(item: ItemId) -> ItemMedia {
    let mut audio = MediaStream::new(1, MediaStreamType::Audio);
    audio.codec = Some("eac3".to_owned());
    audio.audio.channels = Some(6);
    audio.audio.sample_rate = Some(48_000);
    audio.audio.channel_layout = Some("5.1".to_owned());
    audio.flags.is_forced = true;
    let mut subtitle = MediaStream::new(2, MediaStreamType::Subtitle);
    subtitle.codec = Some("srt".to_owned());
    subtitle.is_external = true;
    subtitle.path = Some("/movies/Heat.en.srt".to_owned());
    ItemMedia {
        item,
        streams: vec![video_stream(), audio, subtitle],
        chapters: vec![
            Chapter {
                start_position_ticks: 0,
                name: Some("Opening".to_owned()),
                image: None,
            },
            Chapter {
                start_position_ticks: 600_000_000,
                name: None,
                image: None,
            },
        ],
        attachments: vec![MediaAttachment {
            index: 3,
            codec: Some("ttf".to_owned()),
            codec_tag: Some("[0][0][0][0]".to_owned()),
            comment: None,
            file_name: Some("font.ttf".to_owned()),
            mime_type: Some("font/ttf".to_owned()),
        }],
    }
}

#[foxden_test_database::test]
async fn media_round_trips(pool: PgPool) {
    let database = Database::from_pool(pool).await.expect("migrations apply");
    let heat = movie("/movies/Heat.mkv");
    let other = movie("/movies/Ronin.mkv");
    database
        .items()
        .save_many(&[heat.clone(), other.clone()])
        .await
        .unwrap();
    let saved = media(heat.id);
    let written = database.items().save_media(&[&saved]).await.unwrap();
    assert_eq!(written, 6, "three streams, two chapters, one attachment");
    let loaded = database
        .items()
        .media_of(&[heat.id, other.id])
        .await
        .unwrap();
    assert_eq!(loaded[&heat.id], saved);
    assert_eq!(
        loaded[&other.id],
        ItemMedia::new(other.id),
        "nothing stored"
    );
}

#[foxden_test_database::test]
async fn saving_replaces(pool: PgPool) {
    let database = Database::from_pool(pool).await.expect("migrations apply");
    let heat = movie("/movies/Heat.mkv");
    database.items().save(&heat).await.unwrap();
    database
        .items()
        .save_media(&[&media(heat.id)])
        .await
        .unwrap();
    let mut reprobed = ItemMedia::new(heat.id);
    reprobed.streams = vec![MediaStream::new(0, MediaStreamType::Audio)];
    let written = database.items().save_media(&[&reprobed]).await.unwrap();
    assert_eq!(written, 6 + 1, "old rows deleted, one written");
    let loaded = database.items().media_of(&[heat.id]).await.unwrap();
    assert_eq!(loaded[&heat.id], reprobed);
    database.items().delete(heat.id).await.unwrap();
    let gone = database.items().media_of(&[heat.id]).await.unwrap();
    assert_eq!(
        gone[&heat.id],
        ItemMedia::new(heat.id),
        "deleted with the item"
    );
}

#[foxden_test_database::test]
async fn chapter_images_are_set_and_outlive_a_probe(pool: PgPool) {
    let database = Database::from_pool(pool).await.expect("migrations apply");
    let heat = movie("/movies/Heat.mkv");
    database.items().save(&heat).await.expect("saved");
    let mut saved = media(heat.id);
    database.items().save_media(&[&saved]).await.expect("saved");
    let written = DateTime::parse_from_rfc3339("2024-05-01T10:00:00Z")
        .expect("a time")
        .with_timezone(&Utc);
    saved.chapters[1].image = Some(ChapterImage {
        path: "/data/chapters/1.jpg".to_owned(),
        date_modified: written,
    });
    let changed = database
        .items()
        .save_chapter_images(heat.id, &saved.chapters)
        .await
        .expect("saved");
    assert_eq!(changed, 1, "only the chapter whose picture changed");
    let loaded = database.items().media_of(&[heat.id]).await.expect("reads");
    assert_eq!(loaded[&heat.id], saved);

    // A probe finds the chapters again, without pictures.
    let mut reprobed = media(heat.id);
    reprobed.chapters.push(Chapter {
        start_position_ticks: 1_200_000_000,
        name: None,
        image: None,
    });
    database
        .items()
        .save_media(&[&reprobed])
        .await
        .expect("saved");
    let loaded = database.items().media_of(&[heat.id]).await.expect("reads");
    let images: Vec<Option<&str>> = loaded[&heat.id]
        .chapters
        .iter()
        .map(|chapter| chapter.image.as_ref().map(|image| image.path.as_str()))
        .collect();
    assert_eq!(
        images,
        [None, Some("/data/chapters/1.jpg"), None],
        "kept by start"
    );
}

#[foxden_test_database::test]
async fn a_track_has_lyrics_while_a_lyrics_stream_is_stored(pool: PgPool) {
    let database = Database::from_pool(pool).await.expect("migrations apply");
    let id = ItemId::from_key(
        ItemKind::Audio,
        "/music/01.flac",
        "/config",
        PathCase::Sensitive,
    )
    .expect("tracks have a type");
    let mut track = Item::new(id, ItemKind::Audio, "Song");
    track.audio = Some(AudioData::default());
    database.items().save(&track).await.expect("saved");
    let has_lyrics = || async {
        let stored = database
            .items()
            .get(id)
            .await
            .expect("reads")
            .expect("stored");
        stored.audio.expect("audio").has_lyrics
    };
    assert!(!has_lyrics().await, "no streams yet");
    let mut media = ItemMedia::new(id);
    media.streams = vec![
        MediaStream::new(0, MediaStreamType::Audio),
        MediaStream::new(1, MediaStreamType::Lyric),
    ];
    database.items().save_media(&[&media]).await.expect("saved");
    assert!(has_lyrics().await, "the lyrics stream");
    media.streams.pop();
    database.items().save_media(&[&media]).await.expect("saved");
    assert!(!has_lyrics().await, "gone with the stream");
}
