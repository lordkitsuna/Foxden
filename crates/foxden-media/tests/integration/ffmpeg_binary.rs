//! Finding jellyfin-ffmpeg (skipped when it is not installed here).

use std::path::PathBuf;

use foxden_media::bitstream_options::BitstreamOptions;
use foxden_media::ffmpeg_binary::FfmpegBinary;
use foxden_media::ffmpeg_binary::FfmpegSource;

fn tools() -> Option<PathBuf> {
    let dir = std::env::var_os("JELLYFIN_FFMPEG_DIR").map_or_else(
        || PathBuf::from("/home/claude/tools/jellyfin-ffmpeg"),
        PathBuf::from,
    );
    dir.join("ffmpeg").exists().then_some(dir)
}

#[test]
fn the_startup_option_wins() {
    let Some(dir) = tools() else { return };
    let ffmpeg = dir.join("ffmpeg");
    let found = FfmpegBinary::find(Some(&ffmpeg.to_string_lossy()), Some("/nowhere/ffmpeg"))
        .expect("jellyfin-ffmpeg is valid");
    assert_eq!(found.ffmpeg, ffmpeg);
    assert_eq!(found.ffprobe, dir.join("ffprobe"));
    assert!(found.pause_key_supported, "jellyfin-ffmpeg 7 pauses on p");
    assert_eq!(
        found.bitstream_options,
        BitstreamOptions::all(),
        "jellyfin-ffmpeg 7 removes Dolby Vision and HDR10+ metadata"
    );
    assert!(found.tonemapx_supported, "jellyfin-ffmpeg has tonemapx");
    assert!(
        found.version.as_slice() >= [4, 4].as_slice(),
        "{:?}",
        found.version
    );
}

#[test]
fn a_bad_choice_is_not_passed_over() {
    let missing = FfmpegBinary::find(None, Some("/nowhere/ffmpeg")).expect_err("no such file");
    assert_eq!(missing.origin, FfmpegSource::EncodingConfig);
    assert_eq!(missing.path, "/nowhere/ffmpeg");
}
