//! Short test media made with ffmpeg, stored as the fixture's Heat.

use jf_core::FileData;
use jf_core::MediaType;
use jf_db::ItemKeyframes;
use jf_db::ItemMedia;
use jf_probe::ProbedFile;
use jf_probe::ProbedItem;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;

use super::Fixture;

/// A 640x360 MPEG-2 + 5.1 AC-3 Matroska file of `seconds`.
pub fn make_source(folder: &Path, seconds: u32) -> PathBuf {
    make_coded_source(folder, seconds, &["-c:v", "mpeg2video", "-q:v", "5"])
}

/// A 640x360 Matroska file of `seconds` with the video encoded by
/// `video_options` (ffmpeg options) and 5.1 AC-3 audio.
pub fn make_coded_source(folder: &Path, seconds: u32, video_options: &[&str]) -> PathBuf {
    let tools = std::env::var_os("JELLYFIN_FFMPEG_DIR").map_or_else(
        || PathBuf::from("/home/claude/tools/jellyfin-ffmpeg"),
        PathBuf::from,
    );
    let path = folder.join("source.mkv");
    let video = format!("testsrc2=size=640x360:rate=25:duration={seconds}");
    let audio = format!(
        "sine=frequency=440:duration={seconds},pan=5.1|c0=c0|c1=c0|c2=c0|c3=c0|c4=c0|c5=c0"
    );
    let status = Command::new(tools.join("ffmpeg"))
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(["-f", "lavfi", "-i", &video, "-f", "lavfi", "-i", &audio])
        .args(video_options)
        .args(["-c:a", "ac3"])
        .arg(&path)
        .status()
        .expect("ffmpeg runs");
    assert!(status.success(), "the source is made");
    path
}

/// Heat as the file at `path`.
pub async fn store_as_heat(f: &Fixture, path: &Path) {
    let probe = jf_probe::probe_file(path).expect("probe");
    let file = ProbedFile {
        item: ProbedItem::Video,
        video_type: None,
        path,
    };
    let info = jf_probe::media_info(&probe, &file);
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
