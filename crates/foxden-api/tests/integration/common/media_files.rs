//! Short test media made with ffmpeg, stored as the fixture's Heat.

use foxden_core::FileData;
use foxden_core::MediaType;
use foxden_db::ItemKeyframes;
use foxden_db::ItemMedia;
use foxden_probe::ProbedFile;
use foxden_probe::ProbedItem;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;

use super::Fixture;

/// A 640x360 MPEG-2 + 5.1 AC-3 Matroska file of `seconds`.
pub fn make_source(folder: &Path, seconds: u32) -> PathBuf {
    make_coded_source(folder, seconds, &["-c:v", "mpeg2video", "-q:v", "5"])
}

/// A 640x360 Matroska file of `seconds` with the video encoded by
/// `video_options` (ffmpeg options) and 5.1 E-AC-3 audio (decoded
/// natively; AC-3 is ffmpeg's, ADR 0040).
pub fn make_coded_source(folder: &Path, seconds: u32, video_options: &[&str]) -> PathBuf {
    let tools = std::env::var_os("JELLYFIN_FFMPEG_DIR")
        .map(PathBuf::from)
        .expect("JELLYFIN_FFMPEG_DIR is set (the caller found ffmpeg)");
    let path = folder.join("source.mkv");
    let video = format!("testsrc2=size=640x360:rate=25:duration={seconds}");
    let audio = format!(
        "sine=frequency=440:duration={seconds},pan=5.1|c0=c0|c1=c0|c2=c0|c3=c0|c4=c0|c5=c0"
    );
    let status = Command::new(tools.join("ffmpeg"))
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(["-f", "lavfi", "-i", &video, "-f", "lavfi", "-i", &audio])
        .args(video_options)
        .args(["-c:a", "eac3"])
        .arg(&path)
        .status()
        .expect("ffmpeg runs");
    assert!(status.success(), "the source is made");
    path
}

/// Heat as the file at `path`.
pub async fn store_as_heat(f: &Fixture, path: &Path) {
    let probe = foxden_probe::probe_file(path).expect("probe");
    let file = ProbedFile {
        item: ProbedItem::Video,
        video_type: None,
        path,
    };
    let info = foxden_probe::media_info(&probe, &file);
    let mut heat = f.heat.clone();
    heat.media_type = Some(MediaType::Video);
    heat.path = Some(path.to_string_lossy().into_owned());
    heat.run_time_ticks = info.run_time_ticks;
    heat.file = Some(FileData {
        container: info.container.clone(),
        size: info.size,
        total_bitrate: info.bitrate,
        ..FileData::default()
    });
    f.database.items().save(&heat).await.expect("heat");
    let media = ItemMedia {
        item: heat.id,
        streams: info.streams,
        chapters: Vec::new(),
        attachments: Vec::new(),
    };
    let items = f.database.items();
    items.save_media(&[&media]).await.expect("media");
    let keyframes = ItemKeyframes {
        item: heat.id,
        keyframes: probe.keyframes.clone(),
    };
    items
        .save_keyframes(&[&keyframes])
        .await
        .expect("keyframes");
}

/// An audio-only episode (ADR 0031 tests): `lead` seconds of its own tune,
/// a 40 s opening tune every episode shares, 150 s of its own tune, a
/// 30 s shared ending tune and 5 s of its own tune (`lead + 225` s in all,
/// so the opening is in the first quarter).
/// Own tunes use different pitch classes, as chromaprint folds octaves.
pub fn make_episode_audio(folder: &Path, number: u32, lead: u32) -> PathBuf {
    let tools = std::env::var_os("JELLYFIN_FFMPEG_DIR")
        .map(PathBuf::from)
        .expect("JELLYFIN_FFMPEG_DIR is set (the caller found ffmpeg)");
    let path = folder.join(format!("E{number}.mka"));
    let opening = "aevalsrc=0.4*sin(2*PI*(220+55*floor(mod(2*t\\,8)))*t)\
                   +0.2*sin(2*PI*(660+30*floor(mod(3*t\\,5)))*t):s=44100:d=40";
    let ending = "aevalsrc=0.4*sin(2*PI*(330+40*floor(mod(t\\,6)))*t)\
                  *(0.6+0.4*sin(2*PI*0.5*t)):s=44100:d=30";
    let own = |seconds: u32, salt: u32| {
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
    let mut command = Command::new(tools.join("ffmpeg"));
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
