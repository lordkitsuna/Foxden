//! Jellyfin's subtitle parser tests (`SrtParserTests`) on its test files
//! (`testdata/subtitles`, copied from Jellyfin's tests).

use std::path::PathBuf;

use jf_media::subtitles::SubtitleError;
use jf_media::subtitles::subtitle_parser;

fn file(name: &str) -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata/subtitles")
        .join(name);
    std::fs::read(path).expect("test file")
}

/// `TimeSpan.Parse("hh:mm:ss.fff").Ticks`.
fn ticks(hours: i64, minutes: i64, seconds: i64, milliseconds: i64) -> i64 {
    (((hours * 60 + minutes) * 60 + seconds) * 1000 + milliseconds) * 10_000
}

#[test]
fn srt_parse_valid() {
    let track = subtitle_parser::parse(&file("example.srt"), "srt").expect("parses");
    assert_eq!(track.events.len(), 2, "{track:?}");
    let first = &track.events[0];
    assert_eq!(first.id, "1");
    assert_eq!(
        (first.start_ticks, first.end_ticks),
        (ticks(0, 2, 17, 440), ticks(0, 2, 20, 375))
    );
    assert_eq!(
        first.text,
        "Senator, we're making\nour final approach into Coruscant."
    );
    let second = &track.events[1];
    assert_eq!(second.id, "2");
    assert_eq!(
        (second.start_ticks, second.end_ticks),
        (ticks(0, 2, 20, 476), ticks(0, 2, 22, 501))
    );
    assert_eq!(second.text, "Very good, Lieutenant.");
}

#[test]
fn srt_parse_empty_newline_between_text() {
    let track = subtitle_parser::parse(&file("example2.srt"), "srt").expect("parses");
    assert_eq!(track.events.len(), 2, "{track:?}");
    let first = &track.events[0];
    assert_eq!(first.id, "311");
    assert_eq!(
        (first.start_ticks, first.end_ticks),
        (ticks(0, 16, 46, 465), ticks(0, 16, 49, 9))
    );
    assert_eq!(
        first.text,
        "Una vez que la gente se entere\n\nde que ustedes están aquí,"
    );
    let second = &track.events[1];
    assert_eq!(second.id, "312");
    assert_eq!(
        second.text,
        "este lugar se convertirá\n\nen un maldito zoológico."
    );
}

#[test]
fn unsupported_and_empty() {
    assert_eq!(
        subtitle_parser::parse(b"x", "xyz"),
        Err(SubtitleError::UnsupportedExtension("xyz".to_owned()))
    );
    assert_eq!(
        subtitle_parser::parse(b"just text\n", "srt"),
        Err(SubtitleError::NoParagraphs("srt".to_owned()))
    );
}
