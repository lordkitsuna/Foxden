//! `PgsDecoder` against jellyfin-ffmpeg: hand-made `.sup` files overlaid
//! on black by ffmpeg (`overlay=format=rgb`, straight alpha) and by
//! blending our bitmaps the same way, frame by frame.

use std::path::Path;
use std::path::PathBuf;
use std::process::Command;

use jf_media::subtitles::pgs_decoder::PgsDecoder;
use jf_media::subtitles::subtitle_picture::SubtitlePicture;

/// Frames per second of the comparison, and how many.
const FRAME_RATE: u32 = 10;
const FRAMES: u32 = 20;
// Segment types.
const PALETTE: u8 = 0x14;
const OBJECT: u8 = 0x15;
const PRESENTATION: u8 = 0x16;
const END: u8 = 0x80;
// Composition states.
const NORMAL: u8 = 0;
const EPOCH_START: u8 = 0x80;
// Object reference flags.
const CROPPED: u8 = 0x80;
const FORCED: u8 = 0x40;

fn ffmpeg() -> Option<PathBuf> {
    let dir = std::env::var_os("JELLYFIN_FFMPEG_DIR").map_or_else(
        || PathBuf::from("/home/claude/tools/jellyfin-ffmpeg"),
        PathBuf::from,
    );
    let ffmpeg = dir.join("ffmpeg");
    ffmpeg.exists().then_some(ffmpeg)
}

/// The size the subtitles are authored for (and the comparison's).
#[derive(Debug, Clone, Copy)]
struct Canvas {
    width: u32,
    height: u32,
}

/// An object a presentation shows, where.
struct Placement {
    id: u16,
    x: u32,
    y: u32,
    flags: u8,
}

fn place(id: u16, x: u32, y: u32, flags: u8) -> Placement {
    Placement { id, x, y, flags }
}

/// The segments shown at `pts` (90 kHz).
struct DisplaySet {
    pts: u32,
    data: Vec<u8>,
}

/// 90 kHz ticks of `frames` comparison frames.
fn at_frame(frames: u32) -> u32 {
    frames * 90_000 / FRAME_RATE
}

fn be16(value: u32) -> [u8; 2] {
    u16::try_from(value).expect("16 bits").to_be_bytes()
}

fn segment(kind: u8, payload: &[u8]) -> Vec<u8> {
    let mut data = vec![kind];
    data.extend_from_slice(&be16(u32::try_from(payload.len()).expect("short")));
    data.extend_from_slice(payload);
    data
}

/// Run-length rows (`index(x, y)` per pixel) as PGS codes them.
fn rle(width: u32, height: u32, index: impl Fn(u32, u32) -> u8) -> Vec<u8> {
    let mut data = Vec::new();
    for y in 0..height {
        let mut x = 0;
        while x < width {
            let colour = index(x, y);
            let mut run = 1;
            while x + run < width && index(x + run, y) == colour && run < 16_383 {
                run += 1;
            }
            if colour != 0 && run <= 2 {
                for _ in 0..run {
                    data.push(colour);
                }
            } else {
                let [high, low] = be16(run);
                let colour_flag = if colour == 0 { 0 } else { 0x80 };
                data.push(0);
                if run < 64 {
                    data.push(colour_flag | low);
                } else {
                    data.extend_from_slice(&[colour_flag | 0x40 | high, low]);
                }
                if colour != 0 {
                    data.push(colour);
                }
            }
            x += run;
        }
        data.extend_from_slice(&[0, 0]);
    }
    data
}

/// The object segments of object `id`, its data split after `split`
/// bytes (all of it in one segment when `None`).
fn object(id: u16, width: u32, height: u32, data: &[u8], split: Option<usize>) -> Vec<u8> {
    let length = u32::try_from(data.len() + 4).expect("short").to_be_bytes();
    let split = split.unwrap_or(data.len());
    let sequence = if split == data.len() { 0xC0 } else { 0x80 };
    let [id_high, id_low] = id.to_be_bytes();
    let mut first = vec![
        id_high, id_low, 0, sequence, length[1], length[2], length[3],
    ];
    first.extend_from_slice(&be16(width));
    first.extend_from_slice(&be16(height));
    first.extend_from_slice(&data[..split]);
    let mut segments = segment(OBJECT, &first);
    if split < data.len() {
        let mut rest = vec![id_high, id_low, 0, 0x40];
        rest.extend_from_slice(&data[split..]);
        segments.extend(segment(OBJECT, &rest));
    }
    segments
}

/// A presentation segment: composition `number` in `state`, palette
/// `palette_id` (`update`: 0x80 when only the palette changes).
fn presentation(
    canvas: Canvas,
    number: u16,
    state: u8,
    (update, palette_id): (u8, u8),
    placements: &[Placement],
) -> Vec<u8> {
    let mut payload = Vec::new();
    payload.extend_from_slice(&be16(canvas.width));
    payload.extend_from_slice(&be16(canvas.height));
    payload.push(0x10);
    payload.extend_from_slice(&number.to_be_bytes());
    payload.extend_from_slice(&[
        state,
        update,
        palette_id,
        u8::try_from(placements.len()).expect("few"),
    ]);
    for placement in placements {
        payload.extend_from_slice(&placement.id.to_be_bytes());
        payload.extend_from_slice(&[0, placement.flags]);
        payload.extend_from_slice(&be16(placement.x));
        payload.extend_from_slice(&be16(placement.y));
        if placement.flags & CROPPED != 0 {
            payload.extend_from_slice(&[0, 0, 0, 0, 0, 4, 0, 4]);
        }
    }
    segment(PRESENTATION, &payload)
}

/// Palette 0 with `entries` (index, Y, Cr, Cb, alpha).
fn palette(entries: &[[u8; 5]]) -> Vec<u8> {
    let mut payload = vec![0, 0];
    for entry in entries {
        payload.extend_from_slice(entry);
    }
    segment(PALETTE, &payload)
}

const COLOURS: [[u8; 5]; 5] = [
    [1, 235, 128, 128, 255],
    [2, 81, 240, 90, 200],
    [3, 145, 34, 54, 128],
    [4, 41, 110, 240, 64],
    [5, 180, 160, 40, 255],
];

/// A 40x10 object of colours 1-4.
fn checks() -> Vec<u8> {
    rle(40, 10, |x, y| {
        1 + u8::try_from((x / 10 + y / 5) % 4).expect("small")
    })
}

/// A 300x20 object of colour 5 and transparent blocks.
fn blocks() -> Vec<u8> {
    rle(
        300,
        20,
        |x, y| if (x / 100 + y / 10) % 2 == 0 { 5 } else { 0 },
    )
}

/// An empty set at 0, so ffmpeg (which starts each input at its first
/// time) keeps the times as written.
fn start(canvas: Canvas) -> DisplaySet {
    let mut data = presentation(canvas, 0, EPOCH_START, (0, 0), &[]);
    data.extend(segment(END, &[]));
    DisplaySet { pts: 0, data }
}

/// Two objects (one fragmented, one forced and cropped) at frame 5,
/// cleared at 10, shown again at 12 with a new palette alone.
fn clean_sets(canvas: Canvas) -> Vec<DisplaySet> {
    let placements = [
        place(0, 10, 20, 0),
        place(1, canvas.width - 310, canvas.height - 30, FORCED | CROPPED),
    ];
    let mut shown = presentation(canvas, 1, EPOCH_START, (0, 0), &placements);
    shown.extend(palette(&COLOURS));
    shown.extend(object(0, 40, 10, &checks(), None));
    shown.extend(object(1, 300, 20, &blocks(), Some(37)));
    shown.extend(segment(END, &[]));
    let mut cleared = presentation(canvas, 2, NORMAL, (0, 0), &[]);
    cleared.extend(segment(END, &[]));
    let mut repainted = presentation(canvas, 3, NORMAL, (0x80, 0), &placements);
    repainted.extend(palette(&[[1, 128, 128, 128, 255], [5, 60, 200, 200, 180]]));
    repainted.extend(segment(END, &[]));
    vec![
        start(canvas),
        DisplaySet {
            pts: at_frame(5),
            data: shown,
        },
        DisplaySet {
            pts: at_frame(10),
            data: cleared,
        },
        DisplaySet {
            pts: at_frame(12),
            data: repainted,
        },
    ]
}

/// Damage ffmpeg gets past: at 10 a new epoch resends palette 0 in part
/// (the slot keeps the rest) and object 0, shown past the canvas edge
/// (moved to 0,0) with object 1, gone with the old epoch; at 14 object 0
/// is resent too large (the old one stays) beside object 2, whose data
/// is short; at 17 a missing palette (no picture: the last stays).
fn damaged_sets(canvas: Canvas) -> Vec<DisplaySet> {
    let both = [place(0, 10, 20, 0), place(1, 100, 100, 0)];
    let mut shown = presentation(canvas, 1, EPOCH_START, (0, 0), &both);
    shown.extend(palette(&COLOURS));
    shown.extend(object(0, 40, 10, &checks(), None));
    shown.extend(object(1, 300, 20, &blocks(), None));
    shown.extend(segment(END, &[]));
    let moved = [place(0, canvas.width + 5, 20, 0), place(1, 100, 100, 0)];
    let mut new_epoch = presentation(canvas, 2, EPOCH_START, (0, 0), &moved);
    new_epoch.extend(palette(&[[1, 128, 128, 128, 255]]));
    new_epoch.extend(object(0, 40, 10, &checks(), None));
    new_epoch.extend(segment(END, &[]));
    let mixed = [place(0, 10, 40, 0), place(2, 10, 80, 0)];
    let mut damaged = presentation(canvas, 3, NORMAL, (0, 0), &mixed);
    let wide = rle(canvas.width + 80, 2, |_, _| 5);
    damaged.extend(object(0, canvas.width + 80, 2, &wide, None));
    let short = blocks();
    damaged.extend(object(2, 300, 20, &short[..short.len() / 2], None));
    damaged.extend(segment(END, &[]));
    let mut unpainted = presentation(canvas, 4, NORMAL, (0, 1), &mixed);
    unpainted.extend(segment(END, &[]));
    vec![
        start(canvas),
        DisplaySet {
            pts: at_frame(5),
            data: shown,
        },
        DisplaySet {
            pts: at_frame(10),
            data: new_epoch,
        },
        DisplaySet {
            pts: at_frame(14),
            data: damaged,
        },
        DisplaySet {
            pts: at_frame(17),
            data: unpainted,
        },
    ]
}

/// The segments of `data`, each with its header.
fn segments(data: &[u8]) -> Vec<&[u8]> {
    let mut list = Vec::new();
    let mut at = 0;
    while at < data.len() {
        let length = usize::from(u16::from_be_bytes([data[at + 1], data[at + 2]]));
        list.push(&data[at..at + 3 + length]);
        at += 3 + length;
    }
    list
}

/// The display sets as a `.sup` file, one `PG` header per segment.
fn sup(sets: &[DisplaySet]) -> Vec<u8> {
    let mut file = Vec::new();
    for set in sets {
        for segment in segments(&set.data) {
            file.extend_from_slice(b"PG");
            file.extend_from_slice(&set.pts.to_be_bytes());
            file.extend_from_slice(&0_u32.to_be_bytes());
            file.extend_from_slice(segment);
        }
    }
    file
}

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

/// Our picture blended on black as RGB.
fn blend(picture: Option<&SubtitlePicture>, canvas: Canvas) -> Vec<u8> {
    let mut frame = vec![0_u8; (canvas.width * canvas.height * 3) as usize];
    let Some(picture) = picture else {
        return frame;
    };
    for bitmap in &picture.bitmaps {
        for row in 0..bitmap.height {
            for column in 0..bitmap.width {
                let source = ((row * bitmap.width + column) * 4) as usize;
                let alpha = u32::from(bitmap.rgba[source + 3]);
                let target = (((bitmap.y + row) * canvas.width + bitmap.x + column) * 3) as usize;
                for channel in 0..3 {
                    let value = u32::from(bitmap.rgba[source + channel]);
                    frame[target + channel] =
                        u8::try_from((value * alpha + 127) / 255).expect("byte");
                }
            }
        }
    }
    frame
}

/// Our pictures, fed a segment per packet (as the `.sup` demuxer gives
/// them) or a display set per packet (as Matroska stores them).
fn decode(sets: &[DisplaySet], by_segment: bool) -> Vec<SubtitlePicture> {
    let mut decoder = PgsDecoder::new();
    let mut pictures = Vec::new();
    for set in sets {
        let packets = if by_segment {
            segments(&set.data)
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
    std::fs::write(&path, sup(sets)).expect("write the subtitles");
    let frames = ffmpeg_frames(ffmpeg, &path, canvas);
    assert_eq!(frames.len(), FRAMES as usize, "{canvas:?}: every frame");
    let ours = decode(sets, true);
    assert_eq!(ours.len(), pictures, "{canvas:?}: pictures");
    assert_eq!(decode(sets, false), ours, "{canvas:?}: whole display sets");
    let mut lit_frames = 0;
    for (index, theirs) in frames.iter().enumerate() {
        let time = i64::from(at_frame(u32::try_from(index).expect("few")));
        let picture = ours
            .iter()
            .rev()
            .find(|picture| picture.pts.is_some_and(|pts| pts <= time));
        let blended = blend(picture, canvas);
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
    let Some(ffmpeg) = ffmpeg() else {
        eprintln!("no jellyfin-ffmpeg; skipped");
        return;
    };
    // BT.601 palettes up to 576 lines, BT.709 above.
    for (width, height) in [(320, 240), (720, 576), (720, 578), (1280, 720)] {
        let canvas = Canvas { width, height };
        check(&ffmpeg, canvas, &clean_sets(canvas), 4);
    }
}

#[test]
fn damaged_pgs_decodes_as_ffmpeg_overlays_it() {
    let Some(ffmpeg) = ffmpeg() else {
        eprintln!("no jellyfin-ffmpeg; skipped");
        return;
    };
    let canvas = Canvas {
        width: 720,
        height: 576,
    };
    // The set with a missing palette gives no picture.
    check(&ffmpeg, canvas, &damaged_sets(canvas), 4);
}
