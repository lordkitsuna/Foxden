//! The subtitle cache filled from a probe (ADR 0021): the tracks land at
//! Jellyfin's paths with ffmpeg's bytes, and the source record marks them
//! stale once the file changes.

use std::fs;
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;
use std::time::SystemTime;

use foxden_media::subtitles::SubtitleCache;
use foxden_media::subtitles::extracted_format::ExtractedFormat;
use foxden_media::subtitles::subtitle_extraction;
use uuid::Uuid;

fn media(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata/media")
        .join(name)
}

/// A copy of fixture `name` in `folder`.
fn copy(name: &str, folder: &Path) -> PathBuf {
    let path = folder.join(name);
    fs::copy(media(name), &path).expect("copy fixture");
    path
}

#[test]
fn probe_fills_the_cache() {
    let folder = tempfile::tempdir().expect("temp dir");
    let source = copy("ass_vtt_subs.mkv", folder.path());
    let data_path = folder.path().join("data");
    let cache = SubtitleCache::new(&data_path, Uuid::from_u128(0xab12));
    assert!(!cache.is_current(&source, false), "nothing cached yet");

    let probe = foxden_probe::probe_file(&source).expect("probe");
    assert_eq!(
        cache
            .store_extracted(&source, &probe, false)
            .expect("store"),
        2,
        "ASS and WebVTT"
    );
    let ass = fs::read(cache.track_path(1, ExtractedFormat::Ass)).expect("ASS track");
    let oracle = fs::read(media("ass_vtt_subs.1.ass")).expect("oracle");
    assert_eq!(ass, subtitle_extraction::with_ass_font(oracle), "ASS copy");
    let srt = fs::read(cache.track_path(2, ExtractedFormat::Srt)).expect("SRT track");
    assert_eq!(
        srt,
        fs::read(media("ass_vtt_subs.2.srt")).expect("oracle"),
        "WebVTT converted"
    );
    assert!(
        cache.is_current(&source, false),
        "recorded after the tracks"
    );
    let names: Vec<String> = fs::read_dir(cache.folder())
        .expect("folder")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .filter(|name| name.ends_with(".partial"))
        .collect();
    assert!(names.is_empty(), "no temporary files left: {names:?}");

    // A changed file makes the cache stale until it is extracted again.
    let file = fs::File::options().write(true).open(&source).expect("open");
    file.set_modified(SystemTime::now() + Duration::from_secs(60))
        .expect("touch");
    drop(file);
    assert!(
        !cache.is_current(&source, false),
        "stale after the file changed"
    );
    cache
        .store_extracted(&source, &probe, false)
        .expect("store again");
    assert!(cache.is_current(&source, false), "current again");
}

#[test]
fn files_without_text_tracks_are_left_alone() {
    let folder = tempfile::tempdir().expect("temp dir");
    let source = copy("h264_aac.mp4", folder.path());
    let cache = SubtitleCache::new(folder.path(), Uuid::from_u128(0xcd34));
    let probe = foxden_probe::probe_file(&source).expect("probe");
    assert_eq!(
        cache
            .store_extracted(&source, &probe, false)
            .expect("store"),
        0,
        "no tracks"
    );
    assert!(!cache.folder().exists(), "no folder made");
}

#[test]
fn mp4_text_tracks() {
    let folder = tempfile::tempdir().expect("temp dir");
    let source = copy("styled_subs.mp4", folder.path());
    let cache = SubtitleCache::new(folder.path(), Uuid::from_u128(0xef56));
    let probe = foxden_probe::probe_file(&source).expect("probe");
    assert_eq!(
        cache
            .store_extracted(&source, &probe, false)
            .expect("store"),
        1,
        "mov_text"
    );
    assert_eq!(
        fs::read(cache.track_path(1, ExtractedFormat::Srt)).expect("track"),
        fs::read(media("styled_subs.1.srt")).expect("oracle"),
        "mov_text converted"
    );
}
