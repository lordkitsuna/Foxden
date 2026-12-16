//! Jellyfin's subtitle parser tests (`SrtParserTests`) on its test files
//! (`testdata/subtitles`, copied from Jellyfin's tests).

use std::path::PathBuf;

use foxden_media::subtitles::SubtitleError;
use foxden_media::subtitles::subtitle_parser;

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

/// `TimeSpan.Parse("hh:mm:ss.ff").Ticks` (hundredths).
fn ticks_cs(hours: i64, minutes: i64, seconds: i64, hundredths: i64) -> i64 {
    ticks(hours, minutes, seconds, hundredths * 10)
}

#[test]
fn ass_parse_valid() {
    let track = subtitle_parser::parse(&file("example.ass"), "ass").expect("parses");
    assert_eq!(track.events.len(), 1, "{track:?}");
    let event = &track.events[0];
    assert_eq!(event.id, "1");
    assert_eq!(
        (event.start_ticks, event.end_ticks),
        (ticks_cs(0, 0, 1, 18), ticks_cs(0, 0, 6, 85))
    );
    assert_eq!(
        event.text,
        "{\\pos(400,570)}Like an Angel with pity on nobody\nThe second line in subtitle"
    );
}

#[test]
fn ssa_parse_valid() {
    let track = subtitle_parser::parse(&file("example.ssa"), "ssa").expect("parses");
    assert_eq!(track.events.len(), 1, "{track:?}");
    let event = &track.events[0];
    assert_eq!(event.id, "1");
    assert_eq!(
        (event.start_ticks, event.end_ticks),
        (ticks_cs(0, 0, 1, 18), ticks_cs(0, 0, 6, 85))
    );
    assert_eq!(
        event.text,
        "{\\pos(400,570)}Like an angel with pity on nobody"
    );
}

#[test]
fn ssa_parse_multiple_dialogues() {
    // Jellyfin's test text is a verbatim C# string: every line indented.
    let ssa = "[Events]
                Format: Layer, Start, End, Text
                Dialogue: ,0:00:01.18,0:00:01.85,dialogue1
                Dialogue: ,0:00:02.18,0:00:02.85,dialogue2
                Dialogue: ,0:00:03.18,0:00:03.85,dialogue3
                ";
    let track = subtitle_parser::parse(ssa.as_bytes(), "ssa").expect("parses");
    let events: Vec<(&str, &str, i64, i64)> = track
        .events
        .iter()
        .map(|event| {
            (
                event.id.as_str(),
                event.text.as_str(),
                event.start_ticks,
                event.end_ticks,
            )
        })
        .collect();
    assert_eq!(
        events,
        [
            ("1", "dialogue1", 11_800_000, 18_500_000),
            ("2", "dialogue2", 21_800_000, 28_500_000),
            ("3", "dialogue3", 31_800_000, 38_500_000),
        ]
    );
}

#[test]
fn vtt_parse() {
    let vtt = "WEBVTT\n\n00:00:01.000 --> 00:00:02.000 align:start position:10%\n<i>One</i> &amp; two\n\nchapter-2\n00:03.500 --> 00:04.000\nThree\n";
    let track = subtitle_parser::parse(vtt.as_bytes(), "VTT").expect("parses");
    let events: Vec<(&str, &str, i64, i64)> = track
        .events
        .iter()
        .map(|event| {
            (
                event.id.as_str(),
                event.text.as_str(),
                event.start_ticks,
                event.end_ticks,
            )
        })
        .collect();
    assert_eq!(
        events,
        [
            ("1", "{\\an1}<i>One</i> & two", 10_000_000, 20_000_000),
            ("2", "Three", 35_000_000, 40_000_000),
        ],
        "a cue identifier after an empty line is skipped"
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
