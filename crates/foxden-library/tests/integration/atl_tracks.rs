//! ATL-style tag reading on the tagged audio fixtures (ADR 0013).

use std::path::PathBuf;

use foxden_library::metadata;
use foxden_library::metadata::AtlTrack;

fn track(name: &str) -> AtlTrack {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata/media")
        .join(name);
    let probe = foxden_probe::probe_file(&path).expect("probes natively");
    metadata::atl_track(&probe.raw_tags)
}

fn year_and_numbers(track: &AtlTrack) -> (Option<i32>, Option<i32>, Option<i32>) {
    (track.year, track.track_number, track.disc_number)
}

#[test]
fn mp3_id3v2_wins_over_id3v1() {
    let mp3 = track("cbr_cover.mp3");
    assert_eq!(mp3.title.as_deref(), Some("Mp3 Title"));
    assert_eq!(mp3.artist.as_deref(), Some("Mp3 Artist"));
    assert_eq!(mp3.genre.as_deref(), Some("Rock"));
    assert_eq!(year_and_numbers(&mp3), (Some(2026), Some(4), None));
    let old = track("id3v1_only.mp3");
    assert_eq!(
        old.title.as_deref(),
        Some("V1 title  "),
        "ATL keeps ID3v1 space padding; Jellyfin trims"
    );
    assert_eq!(year_and_numbers(&old), (Some(1999), Some(7), None));
}

#[test]
fn flac_and_mp4() {
    let flac = track("cover.flac");
    assert_eq!(flac.album.as_deref(), Some("Flac Album"));
    assert_eq!(year_and_numbers(&flac), (Some(2026), Some(2), None));
    let m4a = track("aac_tags.m4a");
    assert_eq!(m4a.title.as_deref(), Some("Fixture Song"));
    assert_eq!(year_and_numbers(&m4a), (Some(2026), Some(3), None));
    let date = m4a.date.map(|date| date.to_rfc3339());
    assert_eq!(
        date.as_deref(),
        Some("2026-01-01T00:00:00+00:00"),
        "a year alone is January 1"
    );
}
