//! `BurnInScript` against jellyfin-ffmpeg: each text subtitle file in
//! testdata/subtitles/burn-in/ converted as the `subtitles=` filter reads
//! it, compared with ffmpeg's `-c:s ass` output of the same file
//! (`scripts/gen-burn-in-oracles.sh`), our cues' millisecond times
//! written as ffmpeg's `ass` encoder writes centiseconds.

use std::path::PathBuf;

use foxden_media::subtitles::burn_in_script::BurnInScript;

fn folder() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/subtitles/burn-in")
}

/// Centiseconds as the `ass` encoder writes them (hours above 9 clamped).
fn centiseconds(centiseconds: i64) -> String {
    if centiseconds >= 36_000_000 {
        return "9:59:59.99".to_owned();
    }
    format!(
        "{}:{:02}:{:02}.{:02}",
        centiseconds / 360_000,
        centiseconds / 6000 % 60,
        centiseconds / 100 % 60,
        centiseconds % 100
    )
}

/// Our script as ffmpeg's `-c:s ass` writes it: the header's lines, then
/// a `Dialogue` line per cue, its start rounded to centiseconds and its
/// end the start plus the rounded duration.
fn as_ffmpeg_writes(script: &BurnInScript) -> Vec<String> {
    let mut lines: Vec<String> = script.as_str().lines().map(str::to_owned).collect();
    for cue in script.cues() {
        let start_cs = (cue.start_ms + 5) / 10;
        let end_cs = start_cs + (cue.duration_ms + 5) / 10;
        lines.push(format!(
            "Dialogue: 0,{},{},Default,,0,0,0,,{}",
            centiseconds(start_cs),
            centiseconds(end_cs),
            cue.text
        ));
    }
    lines
}

#[test]
fn burn_in_scripts_match_ffmpeg() {
    let mut checked = 0;
    let mut entries: Vec<PathBuf> = std::fs::read_dir(folder())
        .expect("the fixture folder")
        .map(|entry| entry.expect("an entry").path())
        .collect();
    entries.sort();
    for path in entries {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
            .to_owned();
        let Some(format) = [".srt", ".vtt"]
            .into_iter()
            .find(|extension| name.ends_with(extension))
        else {
            continue;
        };
        let charset = name.ends_with(".cp1252.srt").then_some("windows-1252");
        let bytes = std::fs::read(&path).expect("the file");
        let script = BurnInScript::from_file(&bytes, &format[1..], charset).expect("a text format");
        let oracle =
            std::fs::read_to_string(folder().join(format!("{name}.ass"))).expect("its oracle");
        let expected: Vec<&str> = oracle
            .lines()
            .filter(|line| !line.starts_with("; "))
            .collect();
        assert_eq!(as_ffmpeg_writes(&script), expected, "{name}");
        checked += 1;
    }
    assert_eq!(checked, 6, "every fixture compared");
}

#[test]
fn ass_files_pass_through_and_others_are_left_to_ffmpeg() {
    let ass = "[Script Info]\nPlayResX: 640\n";
    let script =
        BurnInScript::from_file(ass.as_bytes(), "ASS", None).expect("ASS is read as it is");
    assert_eq!(script.as_str(), ass, "unchanged");
    assert!(script.cues().is_empty(), "its events are its own");
    assert!(
        BurnInScript::from_file(b"{1}{2}text", "sub", None).is_none(),
        "MicroDVD left to ffmpeg"
    );
}
