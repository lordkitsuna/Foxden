//! `PgsDecoder` against jellyfin-ffmpeg: hand-made `.sup` files overlaid
//! on black by ffmpeg (`overlay=format=rgb`, straight alpha) and by
//! blending our bitmaps the same way, frame by frame.

use std::path::Path;
use std::process::Command;

use foxden_media::subtitles::pgs_decoder::PgsDecoder;
use foxden_media::subtitles::subtitle_picture::SubtitlePicture;

use crate::pgs_script;
use crate::pgs_script::Canvas;
use crate::pgs_script::DisplaySet;
use crate::pgs_script::FRAME_RATE;
use crate::pgs_script::FRAMES;

/// ffmpeg's frames (RGB).
fn ffmpeg_frames(ffmpeg: &Path, sup: &Path, canvas: Canvas) -> Vec<Vec<u8>> {
    let output = Command::new(ffmpeg)
        .args(["-v", "error", "-f", "lavfi", "-i"])
        .arg(format!(
            "color=black:s={}x{}:r={FRAME_RATE}:d={}",
            canvas.width,
            canvas.height,
            FRAMES / FRAME_RATE
        ))
        .arg("-i")
        .arg(sup)
        .args([
            "-filter_complex",
            "[0:v][1:s]overlay=format=rgb,format=rgb24",
            "-f",
            "rawvideo",
            "-",
        ])
        .output()
        .expect("run ffmpeg");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let size = (canvas.width * canvas.height * 3) as usize;
    output
        .stdout
        .chunks_exact(size)
        .map(<[u8]>::to_vec)
        .collect()
}

/// Our pictures, fed a segment per packet (as the `.sup` demuxer gives
/// them) or a display set per packet (as Matroska stores them).
fn decode(sets: &[DisplaySet], by_segment: bool) -> Vec<SubtitlePicture> {
    let mut decoder = PgsDecoder::new();
    let mut pictures = Vec::new();
    for set in sets {
        let packets = if by_segment {
            pgs_script::segments(&set.data)
        } else {
            vec![set.data.as_slice()]
        };
        for packet in packets {
            if let Some(picture) = decoder.decode(packet, Some(i64::from(set.pts))) {
                pictures.push(picture);
            }
        }
    }
    pictures
}

fn check(ffmpeg: &Path, canvas: Canvas, sets: &[DisplaySet], pictures: usize) {
    let dir = tempfile::tempdir().expect("temporary folder");
    let path = dir.path().join("subtitles.sup");
    std::fs::write(&path, pgs_script::sup(sets)).expect("write the subtitles");
    let frames = ffmpeg_frames(ffmpeg, &path, canvas);
    assert_eq!(frames.len(), FRAMES as usize, "{canvas:?}: every frame");
    let ours = decode(sets, true);
    assert_eq!(ours.len(), pictures, "{canvas:?}: pictures");
    assert_eq!(decode(sets, false), ours, "{canvas:?}: whole display sets");
    let mut lit_frames = 0;
    for (index, theirs) in frames.iter().enumerate() {
        let time = i64::from(pgs_script::at_frame(u32::try_from(index).expect("few")));
        let picture = ours
            .iter()
            .rev()
            .find(|picture| picture.pts.is_some_and(|pts| pts <= time));
        let blended = pgs_script::blend(picture, canvas);
        let mut worst = 0;
        for (a, b) in blended.iter().zip(theirs) {
            worst = worst.max(a.abs_diff(*b));
        }
        assert!(worst <= 1, "{canvas:?} frame {index}: off by {worst}");
        if theirs.iter().any(|value| *value > 0) {
            lit_frames += 1;
        }
    }
    assert!(
        lit_frames >= 5,
        "{canvas:?}: subtitles shown on {lit_frames} frames"
    );
}

#[test]
fn pgs_decodes_as_ffmpeg_overlays_it() {
    let Some(ffmpeg) = pgs_script::ffmpeg() else {
        eprintln!("no jellyfin-ffmpeg; skipped");
        return;
    };
    // BT.601 palettes up to 576 lines, BT.709 above.
    for (width, height) in [(320, 240), (720, 576), (720, 578), (1280, 720)] {
        let canvas = Canvas { width, height };
        check(&ffmpeg, canvas, &pgs_script::clean_sets(canvas), 4);
    }
}

#[test]
fn damaged_pgs_decodes_as_ffmpeg_overlays_it() {
    let Some(ffmpeg) = pgs_script::ffmpeg() else {
        eprintln!("no jellyfin-ffmpeg; skipped");
        return;
    };
    let canvas = Canvas {
        width: 720,
        height: 576,
    };
    // The set with a missing palette gives no picture.
    check(&ffmpeg, canvas, &pgs_script::damaged_sets(canvas), 4);
}
