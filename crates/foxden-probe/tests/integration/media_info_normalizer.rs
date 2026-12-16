//! `media_info` on the fixtures' ffprobe oracles and on hand-made probe
//! results.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::path::PathBuf;

use foxden_core::MediaInfo;
use foxden_core::TransportStreamTimestamp;
use foxden_core::Video3DFormat;
use foxden_core::VideoType;
use foxden_probe::ChapterInfo;
use foxden_probe::FormatInfo;
use foxden_probe::ProbeResult;
use foxden_probe::ProbedFile;
use foxden_probe::ProbedItem;
use foxden_probe::StreamInfo;

fn oracle(stem: &str) -> ProbeResult {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join(format!("../../testdata/media/{stem}.ffprobe.json"));
    serde_json::from_str(&fs::read_to_string(&path).expect("oracle exists")).expect("oracle parses")
}

fn normalize(probe: &ProbeResult, item: ProbedItem) -> MediaInfo {
    let file = ProbedFile {
        item,
        video_type: Some(VideoType::VideoFile),
        path: Path::new("/nonexistent"),
    };
    foxden_probe::media_info(probe, &file)
}

#[test]
fn matroska_video_with_subtitles_and_attachment() {
    let info = normalize(&oracle("h264_aac_subs"), ProbedItem::Video);
    assert_eq!(
        info.container.as_deref(),
        Some("mkv"),
        "subtitles rule out webm"
    );
    assert_eq!(info.metadata.name.as_deref(), Some("Probe fixture"));
    assert_eq!(info.run_time_ticks, Some(20_210_000));
    assert_eq!(info.streams.len(), 4);
    assert_eq!(info.attachments.len(), 1);
    assert_eq!(info.attachments[0].file_name.as_deref(), Some("note.txt"));
    assert_eq!(
        info.attachments[0].codec_tag.as_deref(),
        Some("[0][0][0][0]"),
        "kept as is"
    );
    let chapters: Vec<(i64, Option<&str>)> = info
        .chapters
        .iter()
        .map(|chapter| (chapter.start_position_ticks, chapter.name.as_deref()))
        .collect();
    assert_eq!(
        chapters,
        [(0, Some("Opening")), (10_000_000, Some("Ending"))]
    );
    // The container rate equals the video stream's (taken from it), so
    // the total becomes video + the estimated mono AAC rate.
    assert_eq!(info.streams[1].bit_rate, Some(192_000), "estimated");
    assert_eq!(info.bitrate, Some(138_382 + 192_000));
}

#[test]
fn audio_item_tags_and_cover() {
    let info = normalize(&oracle("cover"), ProbedItem::Audio);
    assert_eq!(info.container.as_deref(), Some("flac"));
    assert_eq!(info.run_time_ticks, Some(20_000_000));
    assert_eq!(info.metadata.name.as_deref(), Some("Flac Title"));
    assert_eq!(info.metadata.album.as_deref(), Some("Flac Album"));
    assert_eq!(info.metadata.artists, ["Flac Artist"]);
    assert_eq!(
        info.metadata.album_artists,
        ["Flac Artist"],
        "from the artists"
    );
    assert_eq!(info.metadata.index_number, Some(2), "track 2/9");
    assert_eq!(info.metadata.production_year, Some(2026));
    assert_eq!(
        info.metadata
            .premiere_date
            .map(|date| date.to_rfc3339())
            .as_deref(),
        Some("2026-01-01T00:00:00+00:00")
    );
    assert_eq!(info.attachments.len(), 1, "the attached picture");
    assert_eq!(info.chapters, [], "audio items get no chapters");
    assert_eq!(info.bitrate, Some(145_184));
}

#[test]
fn dates_genres_and_unnamed_chapters() {
    let edge = normalize(&oracle("edge_cases"), ProbedItem::Video);
    assert_eq!(
        edge.metadata
            .premiere_date
            .map(|date| date.to_rfc3339())
            .as_deref(),
        Some("2026-10-29T20:53:20.123456+00:00")
    );
    assert_eq!(
        edge.metadata.production_year,
        Some(2026),
        "from the premiere date"
    );
    assert_eq!(edge.chapters[1].name, None);
    let mp3 = normalize(&oracle("cbr_cover"), ProbedItem::Audio);
    assert_eq!(mp3.metadata.genres, ["Rock"]);
}

fn tags(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for (key, value) in pairs {
        map.insert((*key).to_owned(), (*value).to_owned());
    }
    map
}

fn video_probe(format_name: &str, format_tags: &[(&str, &str)]) -> ProbeResult {
    let video = StreamInfo {
        codec_type: Some("video".to_owned()),
        codec_name: Some("vp9".to_owned()),
        bit_rate: Some("1000".to_owned()),
        ..StreamInfo::default()
    };
    let audio = StreamInfo {
        index: 1,
        codec_type: Some("audio".to_owned()),
        codec_name: Some("eac3".to_owned()),
        channels: Some(6),
        ..StreamInfo::default()
    };
    ProbeResult {
        streams: vec![video, audio],
        format: FormatInfo {
            format_name: Some(format_name.to_owned()),
            bit_rate: Some("5000".to_owned()),
            tags: tags(format_tags),
            ..FormatInfo::default()
        },
        ..ProbeResult::default()
    }
}

#[test]
fn ratings_studios_and_3d() {
    let probe = video_probe(
        "matroska,webm",
        &[
            ("iTunEXTC", "mpaa|PG-13|300|For some violence"),
            ("copyright", "Studio A, Studio B, studio a"),
            ("STEREO_MODE", "Left_Right"),
            ("artist", "Studio B"),
            (
                "iTunMOVI",
                "<plist><dict><key>directors</key><array><dict><key>name</key><string>Dir</string></dict></array><key>end</key></dict></plist>",
            ),
        ],
    );
    let mut probe = probe;
    probe.chapters.push(ChapterInfo {
        start_time: "1.0006".to_owned(),
        ..ChapterInfo::default()
    });
    let info = normalize(&probe, ProbedItem::Video);
    assert_eq!(
        info.chapters[0].start_position_ticks, 10_010_000,
        "whole milliseconds"
    );
    assert_eq!(
        info.container.as_deref(),
        Some("mkv"),
        "E-AC-3 is not WebM audio"
    );
    assert_eq!(info.metadata.official_rating.as_deref(), Some("PG-13"));
    assert_eq!(
        info.metadata.official_rating_description.as_deref(),
        Some("For some violence")
    );
    assert_eq!(
        info.metadata.studios,
        ["Studio A"],
        "distinct, artists excluded"
    );
    assert_eq!(info.video_3d_format, Some(Video3DFormat::FullSideBySide));
    assert_eq!(info.metadata.people.len(), 1, "the iTunes director");
    assert_eq!(
        info.streams[1].bit_rate,
        Some(640_000),
        "5.1 E-AC-3 estimate"
    );
    assert_eq!(
        info.bitrate,
        Some(5_000),
        "the container rate differs from the video's"
    );
}

#[test]
fn transport_stream_timestamps() {
    let path = std::env::temp_dir().join(format!("foxden-probe-ts-{}.m2ts", std::process::id()));
    let mut head = vec![0_u8; 197];
    head[3] = 1;
    head[4] = 0x47;
    head[196] = 0x47;
    fs::write(&path, &head).expect("temp file");
    let probe = video_probe("mpegts", &[]);
    let file = ProbedFile {
        item: ProbedItem::Video,
        video_type: Some(VideoType::VideoFile),
        path: &path,
    };
    let info = foxden_probe::media_info(&probe, &file);
    fs::remove_file(&path).expect("temp file removed");
    assert_eq!(info.container.as_deref(), Some("ts"));
    assert_eq!(info.timestamp, Some(TransportStreamTimestamp::Valid));
    let unreadable = normalize(&probe, ProbedItem::Video);
    assert_eq!(unreadable.timestamp, None);
}

#[test]
fn subtitles_without_a_codec_are_dropped() {
    let mut probe = video_probe("matroska,webm", &[]);
    probe.streams.push(StreamInfo {
        index: 2,
        codec_type: Some("subtitle".to_owned()),
        ..StreamInfo::default()
    });
    let info = normalize(&probe, ProbedItem::Video);
    assert_eq!(info.streams.len(), 2, "only video and audio remain");
}
