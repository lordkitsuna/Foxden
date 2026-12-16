//! `VobSubDecoder` against jellyfin-ffmpeg: a PGS script turned into a
//! DVD subtitle track by ffmpeg's `dvdsub` encoder (in Matroska, beside
//! a lossless black video), demuxed natively and decoded by us, and
//! overlaid by ffmpeg from the same file, frame by frame.

use std::path::Path;
use std::process::Command;

use foxden_media::source_demuxer::SourceDemuxer;
use foxden_media::subtitles::subtitle_picture::SubtitlePicture;
use foxden_media::subtitles::vobsub_decoder::VobSubDecoder;

use crate::pgs_script;
use crate::pgs_script::Canvas;
use crate::pgs_script::DisplaySet;
use crate::pgs_script::FRAME_RATE;

/// Microseconds (ffmpeg's `AV_TIME_BASE`) per second.
const MICROSECONDS: i64 = 1_000_000;

/// A picture with its times in microseconds.
struct Shown {
    picture: SubtitlePicture,
    start: i64,
    end: i64,
}

/// Writes `canvas`'s clean PGS script as a DVD subtitle track beside a
/// black video; `fix_durations` makes each subtitle stop where the next
/// begins, otherwise the encoder stops them at tick 0xFFFF (its "no
/// end", some 745 s on).
fn dvd_file(ffmpeg: &Path, dir: &Path, canvas: Canvas, fix_durations: bool) -> std::path::PathBuf {
    let sup = dir.join("source.sup");
    // A last clear, so that `-fix_sub_duration` (which holds each
    // subtitle until the next) writes the one before it.
    let mut sets = pgs_script::clean_sets(canvas);
    let mut cleared = pgs_script::presentation(canvas, 4, pgs_script::NORMAL, (0, 0), &[]);
    cleared.extend(pgs_script::segment(pgs_script::END, &[]));
    sets.push(DisplaySet {
        pts: pgs_script::at_frame(16),
        data: cleared,
    });
    std::fs::write(&sup, pgs_script::sup(&sets)).expect("write");
    let mkv = dir.join("dvd.mkv");
    let mut command = Command::new(ffmpeg);
    command
        .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
        .arg(format!(
            "color=black:s={}x{}:r={FRAME_RATE}:d={}",
            canvas.width,
            canvas.height,
            pgs_script::FRAMES / FRAME_RATE
        ));
    if fix_durations {
        command.arg("-fix_sub_duration");
    }
    let output = command
        .arg("-i")
        .arg(&sup)
        .args([
            "-map", "0:v", "-map", "1:s", "-c:v", "ffv1", "-c:s", "dvdsub",
        ])
        .arg(&mkv)
        .output()
        .expect("run ffmpeg");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    mkv
}

/// ffmpeg's frames (RGB) of the file's video with its subtitles.
fn ffmpeg_frames(ffmpeg: &Path, mkv: &Path, canvas: Canvas) -> Vec<Vec<u8>> {
    let output = Command::new(ffmpeg)
        .args(["-v", "error", "-i"])
        .arg(mkv)
        .args([
            "-filter_complex",
            "[0:v][0:s]overlay=format=rgb,format=rgb24",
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

/// Our pictures of the file's subtitle track, timed as ffmpeg times
/// them: a 0 end becomes the packet's duration.
fn decode(mkv: &Path) -> Vec<Shown> {
    let mut demuxer = SourceDemuxer::open(mkv).expect("open");
    let stream = demuxer.streams()[1].clone();
    assert!(
        stream
            .codec_private
            .windows(8)
            .any(|window| window == b"palette:"),
        "the DVD subtitle track"
    );
    let mut decoder = VobSubDecoder::new(&stream.codec_private).expect("decoder");
    demuxer.select_streams(&[stream.index]);
    let to_microseconds =
        |ticks: i64| ticks * stream.time_base.num * MICROSECONDS / stream.time_base.den;
    let mut shown = Vec::new();
    while let Some(packet) = demuxer.next_packet().expect("packet") {
        if packet.stream_index != stream.index {
            continue;
        }
        let Some(mut picture) = decoder.decode(&packet.data, packet.pts) else {
            continue;
        };
        if picture.end_ms == 0
            && !picture.bitmaps.is_empty()
            && let Some(duration) = packet.duration
        {
            let milliseconds = to_microseconds(duration) / 1000;
            picture.end_ms = u32::try_from(milliseconds).expect("short");
        }
        let pts = to_microseconds(picture.pts.expect("timed"));
        shown.push(Shown {
            start: pts + i64::from(picture.start_ms) * 1000,
            end: pts + i64::from(picture.end_ms) * 1000,
            picture,
        });
    }
    shown
}

/// What sub2video shows on the video frame at `time`: the last picture
/// started, unless a heartbeat (the frame's time less 1) has passed its
/// end.
fn showing(shown: &[Shown], time: i64) -> Option<&SubtitlePicture> {
    let last = shown.iter().rev().find(|shown| shown.start <= time)?;
    (time - 1 < last.end).then_some(&last.picture)
}

fn check(ffmpeg: &Path, canvas: Canvas, fix_durations: bool) {
    let dir = tempfile::tempdir().expect("temporary folder");
    let mkv = dvd_file(ffmpeg, dir.path(), canvas, fix_durations);
    let frames = ffmpeg_frames(ffmpeg, &mkv, canvas);
    // ffmpeg's output stops soon after the subtitle track ends (its
    // last subtitle event), well before the video's end.
    assert!(frames.len() >= 10, "{} frames", frames.len());
    let shown = decode(&mkv);
    // The objects' corners: (10, 20) and the second object's far edge;
    // its transparent blocks leave no edge clear.
    assert!(shown.len() >= 2, "the shown subtitles");
    let first = &shown[0].picture.bitmaps[0];
    assert_eq!(
        (first.x, first.y, first.width, first.height),
        (10, 20, canvas.width - 20, canvas.height - 30),
        "cropped to what is drawn"
    );
    let mut lit_frames = 0;
    for (index, theirs) in frames.iter().enumerate() {
        let time = i64::try_from(index).expect("few") * MICROSECONDS / i64::from(FRAME_RATE);
        let ours = pgs_script::blend(showing(&shown, time), canvas);
        let mut worst = 0;
        for (a, b) in ours.iter().zip(theirs) {
            worst = worst.max(a.abs_diff(*b));
        }
        assert!(
            worst <= 1,
            "{canvas:?} (fixed durations {fix_durations}) frame {index}: off by {worst}"
        );
        if theirs.iter().any(|value| *value > 0) {
            lit_frames += 1;
        }
    }
    assert!(lit_frames >= 5, "subtitles shown on {lit_frames} frames");
}

#[test]
fn vobsub_decodes_as_ffmpeg_overlays_it() {
    let Some(ffmpeg) = pgs_script::ffmpeg() else {
        eprintln!("no jellyfin-ffmpeg; skipped");
        return;
    };
    for canvas in [
        Canvas {
            width: 720,
            height: 576,
        },
        Canvas {
            width: 720,
            height: 480,
        },
    ] {
        // Stopping at the next subtitle (cleared by the video's
        // heartbeat) and at 0xFFFF (shown until the next).
        check(&ffmpeg, canvas, true);
        check(&ffmpeg, canvas, false);
    }
}
