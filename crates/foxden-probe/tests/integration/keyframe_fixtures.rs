//! Keyframe times (ADR 0019, P11.1a) against ffprobe's keyframe packets
//! for every video fixture (`<name>.keyframes.txt`, made by
//! `scripts/gen-probe-fixtures.sh`).

use std::path::Path;
use std::path::PathBuf;

fn media_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/media")
}

/// The oracle's keyframe times in ticks (ffprobe prints microseconds).
fn oracle(path: &Path) -> Vec<i64> {
    let text = std::fs::read_to_string(path).expect("oracle");
    let mut ticks = Vec::new();
    for line in text.lines() {
        let seconds: f64 = line.parse().expect("seconds");
        #[expect(clippy::cast_possible_truncation, reason = "fixture times are short")]
        ticks.push((seconds * 1e7).round() as i64);
    }
    ticks
}

#[test]
fn keyframes_match_ffprobe() {
    let mut checked = 0;
    let mut mismatches = Vec::new();
    for entry in std::fs::read_dir(media_dir()).expect("media dir") {
        let path = entry.expect("entry").path();
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let Some(stem) = name.strip_suffix(".keyframes.txt") else {
            continue;
        };
        let clip = std::fs::read_dir(media_dir())
            .expect("media dir")
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .find(|candidate| {
                candidate.file_stem().and_then(|found| found.to_str()) == Some(stem)
                    && candidate
                        .extension()
                        .is_some_and(|extension| extension != "json" && extension != "txt")
            })
            .expect("the oracle's clip");
        let probed = foxden_probe::probe_file(&clip).expect("probe");
        let ours = probed
            .keyframes
            .map(|data| data.keyframe_ticks)
            .unwrap_or_default();
        let expected = oracle(&path);
        // Matroska times are whole milliseconds; ffprobe prints microseconds.
        let close = ours.len() == expected.len()
            && ours
                .iter()
                .zip(&expected)
                .all(|(ours, theirs)| (ours - theirs).abs() < 10);
        if !close {
            mismatches.push(format!("{stem}: ours {ours:?}, ffprobe {expected:?}"));
        }
        checked += 1;
    }
    assert!(checked >= 50, "only {checked} oracles found");
    assert!(
        mismatches.is_empty(),
        "keyframe mismatches:\n{}",
        mismatches.join("\n")
    );
}
