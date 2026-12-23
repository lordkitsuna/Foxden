//! Native subtitle extraction against what jellyfin-ffmpeg writes for
//! Jellyfin's extraction command (`scripts/gen-subtitle-oracles.sh`,
//! `testdata/media/<name>.<index>.<ext>`).

use std::path::PathBuf;

use foxden_media::subtitles::subtitle_extraction;

fn media(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata/media")
        .join(name)
}

/// Extracts every subtitle track of `name` and compares each with its
/// oracle file; returns how many were compared.
fn check(name: &str) -> usize {
    let path = media(name);
    let probe = foxden_probe::probe_file(&path).expect("probe");
    let start = subtitle_extraction::probe_start_time(&probe);
    let requests = subtitle_extraction::requests(&probe, true);
    let extracted = subtitle_extraction::extract(&path, start, &requests, None).expect("extract");
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    for track in &extracted {
        let oracle = media(&format!(
            "{stem}.{}.{}",
            track.stream_index,
            track.format.extension()
        ));
        let mut expected = std::fs::read(&oracle).expect("oracle");
        if track.format.extension() == "ass" {
            // Jellyfin's SetAssFont runs on ffmpeg's file afterwards.
            expected = subtitle_extraction::with_ass_font(expected);
        }
        let bytes = track.read_bytes().expect("track");
        assert_eq!(
            String::from_utf8_lossy(&bytes),
            String::from_utf8_lossy(&expected),
            "{name} stream {}",
            track.stream_index
        );
        assert_eq!(
            bytes, expected,
            "{name} stream {} bytes",
            track.stream_index
        );
    }
    extracted.len()
}

#[test]
fn tracks_match_ffmpeg() {
    assert_eq!(check("h264_aac_subs.mkv"), 2, "two SubRip tracks");
    assert_eq!(
        check("edge_blocks.mkv"),
        2,
        "laced and duration-less blocks"
    );
    assert_eq!(
        check("edge_cases.mkv"),
        2,
        "a SubRip track and a converted text track"
    );
    assert_eq!(check("hevc_ac3_eac3_subs.mp4"), 1, "mov_text converted");
    assert_eq!(
        check("ass_vtt_subs.mkv"),
        2,
        "the ASS track (read order, SetAssFont) and the WebVTT one converted"
    );
    assert_eq!(
        check("styled_subs.mp4"),
        1,
        "styled mov_text, styled header"
    );
    assert_eq!(
        check("styled_vtt.mkv"),
        1,
        "WebVTT tags, entities and braces"
    );
}
