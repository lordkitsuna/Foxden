//! Intro and credits detection (ADR 0031) on generated episodes with real
//! jellyfin-ffmpeg (skipped when it is not installed): a shared tune after
//! a lead-in of different length, and a shared ending tune.

use std::path::Path;
use std::path::PathBuf;
use std::process::Command;

use foxden_media::audio_fingerprint;
use foxden_media::audio_fingerprint::AudioPart;
use foxden_media::season_segments;
use foxden_media::season_segments::EpisodeAudio;

const TICKS_PER_SECOND: i64 = 10_000_000;

fn ffmpeg() -> Option<PathBuf> {
    let dir = std::env::var_os("JELLYFIN_FFMPEG_DIR").map_or_else(
        || PathBuf::from("/home/claude/tools/jellyfin-ffmpeg"),
        PathBuf::from,
    );
    let ffmpeg = dir.join("ffmpeg");
    ffmpeg.exists().then_some(ffmpeg)
}

/// An episode: `lead` seconds of its own tune, a 40 s opening tune, 60 s
/// of its own tune, a 30 s ending tune and 5 s of its own tune (`lead + 135` s in
/// all). Episodes differ in their own tunes, as dialogue differs.
fn episode(ffmpeg: &Path, folder: &Path, number: u32, lead: u32) -> PathBuf {
    let path = folder.join(format!("E{number}.mka"));
    let opening = "aevalsrc=0.4*sin(2*PI*(220+55*floor(mod(2*t\\,8)))*t)\
                   +0.2*sin(2*PI*(660+30*floor(mod(3*t\\,5)))*t):s=44100:d=40";
    let ending = "aevalsrc=0.4*sin(2*PI*(330+40*floor(mod(t\\,6)))*t)\
                  *(0.6+0.4*sin(2*PI*0.5*t)):s=44100:d=30";
    let own = |seconds: u32, salt: u32| {
        // Different pitch classes, as chromaprint folds octaves together.
        let base = 150.0 * 2_f64.powf(f64::from(number * 5 + salt * 2) / 12.0);
        let step = 13 + 7 * (number + salt);
        let rate = 1.1 + 0.37 * f64::from(number + salt);
        format!(
            "aevalsrc=0.4*sin(2*PI*({base:.1}+{step}*floor(mod({rate:.2}*t\\,9)))*t)\
             +0.15*sin(2*PI*({base:.1}*3+{step}*floor(mod({rate:.2}*1.7*t\\,4)))*t):s=44100:d={seconds}"
        )
    };
    let inputs = [
        own(lead, 0),
        opening.to_owned(),
        own(60, 1),
        ending.to_owned(),
        own(5, 2),
    ];
    let mut command = Command::new(ffmpeg);
    command.args(["-hide_banner", "-loglevel", "error", "-y"]);
    for input in &inputs {
        command.args(["-f", "lavfi", "-i", input]);
    }
    let status = command
        .args(["-filter_complex", "[0][1][2][3][4]concat=n=5:v=0:a=1"])
        .args(["-c:a", "flac"])
        .arg(&path)
        .status()
        .expect("ffmpeg runs");
    assert!(status.success(), "episode {number} is made");
    path
}

fn seconds(ticks: i64) -> f64 {
    #[expect(clippy::cast_precision_loss, reason = "test durations")]
    let seconds = ticks as f64 / 1e7;
    seconds
}

#[tokio::test]
async fn shared_tunes_are_found_in_each_episode() {
    let Some(ffmpeg) = ffmpeg() else {
        return;
    };
    let folder = tempfile::tempdir().expect("temp dir");
    let leads = [5_u32, 9, 13];
    let mut audio = Vec::new();
    for (number, lead) in (1..).zip(leads) {
        let file = episode(&ffmpeg, folder.path(), number, lead);
        let start =
            audio_fingerprint::fingerprint(&ffmpeg, &file, AudioPart::Start { seconds: 70.0 })
                .await
                .expect("opening fingerprint");
        let end = audio_fingerprint::fingerprint(&ffmpeg, &file, AudioPart::End { seconds: 50.0 })
            .await
            .expect("closing fingerprint");
        audio.push(EpisodeAudio {
            start,
            end,
            end_offset_ticks: i64::from(lead + 135 - 50) * TICKS_PER_SECOND,
        });
    }
    let found = season_segments::detect(&audio);
    for (segments, lead) in found.iter().zip(leads) {
        let intro = segments.intro.expect("an intro");
        let lead = f64::from(lead);
        assert!(
            (seconds(intro.start_ticks) - lead).abs() < 1.0,
            "intro start {intro:?}, lead {lead}"
        );
        assert!(
            (seconds(intro.end_ticks) - (lead + 40.0)).abs() < 1.0,
            "intro end {intro:?}, lead {lead}"
        );
        let credits = segments.credits.expect("credits");
        assert!(
            (seconds(credits.start_ticks) - (lead + 100.0)).abs() < 1.0,
            "credits start {credits:?}"
        );
        assert!(
            (seconds(credits.end_ticks) - (lead + 130.0)).abs() < 1.0,
            "credits end {credits:?}"
        );
    }
}
