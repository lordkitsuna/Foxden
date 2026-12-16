//! `BurnInScript` against jellyfin-ffmpeg: each text subtitle file in
//! testdata/subtitles/burn-in/ converted as the `subtitles=` filter reads
//! it, compared with ffmpeg's `-c:s ass` output of the same file
//! (`scripts/gen-burn-in-oracles.sh`), our millisecond times written as
//! ffmpeg's `ass` encoder writes centiseconds.

use std::path::PathBuf;

use foxden_media::subtitles::burn_in_script::BurnInScript;

fn folder() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/subtitles/burn-in")
}

/// `h:mm:ss.mmm` in milliseconds.
fn milliseconds(time: &str) -> i64 {
    let (clock, fraction) = time.split_once('.').expect("a fraction");
    let mut seconds: i64 = 0;
    for part in clock.split(':') {
        seconds = seconds * 60 + part.parse::<i64>().expect("a number");
    }
    seconds * 1000 + fraction.parse::<i64>().expect("milliseconds")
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

/// Our script's lines as ffmpeg's `-c:s ass` writes them: the start
/// rounded to centiseconds, the end as the start plus the rounded
/// duration.
fn as_ffmpeg_writes(script: &str) -> Vec<String> {
    let mut lines = Vec::new();
    for line in script.lines() {
        let Some(fields) = line.strip_prefix("Dialogue: ") else {
            lines.push(line.to_owned());
            continue;
        };
        let parts: Vec<&str> = fields.splitn(4, ',').collect();
        let (start, end) = (milliseconds(parts[1]), milliseconds(parts[2]));
        let start_cs = (start + 5) / 10;
        let end_cs = start_cs + (end - start + 5) / 10;
        lines.push(format!(
            "Dialogue: {},{},{},{}",
            parts[0],
            centiseconds(start_cs),
            centiseconds(end_cs),
            parts[3]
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
        assert_eq!(as_ffmpeg_writes(script.as_str()), expected, "{name}");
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
    assert!(
        BurnInScript::from_file(b"{1}{2}text", "sub", None).is_none(),
        "MicroDVD left to ffmpeg"
    );
}
