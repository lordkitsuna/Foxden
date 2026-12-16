//! Hand-made PGS scripts (`.sup` display sets) and the blending of
//! picture subtitles on black, shared by the picture subtitle decoder
//! tests (`pgs_decoding`, `vobsub_decoding`).

use std::path::PathBuf;

use foxden_media::subtitles::subtitle_picture::SubtitlePicture;

/// Frames per second of the comparison, and how many.
pub(crate) const FRAME_RATE: u32 = 10;
pub(crate) const FRAMES: u32 = 20;
// Segment types.
pub(crate) const PALETTE: u8 = 0x14;
pub(crate) const OBJECT: u8 = 0x15;
pub(crate) const PRESENTATION: u8 = 0x16;
pub(crate) const END: u8 = 0x80;
// Composition states.
pub(crate) const NORMAL: u8 = 0;
pub(crate) const EPOCH_START: u8 = 0x80;
// Object reference flags.
pub(crate) const CROPPED: u8 = 0x80;
pub(crate) const FORCED: u8 = 0x40;

pub(crate) fn ffmpeg() -> Option<PathBuf> {
    let dir = std::env::var_os("JELLYFIN_FFMPEG_DIR").map_or_else(
        || PathBuf::from("/home/claude/tools/jellyfin-ffmpeg"),
        PathBuf::from,
    );
    let ffmpeg = dir.join("ffmpeg");
    ffmpeg.exists().then_some(ffmpeg)
}

/// The size the subtitles are authored for (and the comparison's).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Canvas {
    pub(crate) width: u32,
    pub(crate) height: u32,
}

/// An object a presentation shows, where.
pub(crate) struct Placement {
    pub(crate) id: u16,
    pub(crate) x: u32,
    pub(crate) y: u32,
    pub(crate) flags: u8,
}

pub(crate) fn place(id: u16, x: u32, y: u32, flags: u8) -> Placement {
    Placement { id, x, y, flags }
}

/// The segments shown at `pts` (90 kHz).
pub(crate) struct DisplaySet {
    pub(crate) pts: u32,
    pub(crate) data: Vec<u8>,
}

/// 90 kHz ticks of `frames` comparison frames.
pub(crate) fn at_frame(frames: u32) -> u32 {
    frames * 90_000 / FRAME_RATE
}

pub(crate) fn be16(value: u32) -> [u8; 2] {
    u16::try_from(value).expect("16 bits").to_be_bytes()
}

pub(crate) fn segment(kind: u8, payload: &[u8]) -> Vec<u8> {
    let mut data = vec![kind];
    data.extend_from_slice(&be16(u32::try_from(payload.len()).expect("short")));
    data.extend_from_slice(payload);
    data
}

/// Run-length rows (`index(x, y)` per pixel) as PGS codes them.
pub(crate) fn rle(width: u32, height: u32, index: impl Fn(u32, u32) -> u8) -> Vec<u8> {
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
pub(crate) fn object(
    id: u16,
    width: u32,
    height: u32,
    data: &[u8],
    split: Option<usize>,
) -> Vec<u8> {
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
pub(crate) fn presentation(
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
pub(crate) fn palette(entries: &[[u8; 5]]) -> Vec<u8> {
    let mut payload = vec![0, 0];
    for entry in entries {
        payload.extend_from_slice(entry);
    }
    segment(PALETTE, &payload)
}

pub(crate) const COLOURS: [[u8; 5]; 5] = [
    [1, 235, 128, 128, 255],
    [2, 81, 240, 90, 200],
    [3, 145, 34, 54, 128],
    [4, 41, 110, 240, 64],
    [5, 180, 160, 40, 255],
];

/// A 40x10 object of colours 1-4.
pub(crate) fn checks() -> Vec<u8> {
    rle(40, 10, |x, y| {
        1 + u8::try_from((x / 10 + y / 5) % 4).expect("small")
    })
}

/// A 300x20 object of colour 5 and transparent blocks.
pub(crate) fn blocks() -> Vec<u8> {
    rle(
        300,
        20,
        |x, y| if (x / 100 + y / 10) % 2 == 0 { 5 } else { 0 },
    )
}

/// An empty set at 0, so ffmpeg (which starts each input at its first
/// time) keeps the times as written.
pub(crate) fn start(canvas: Canvas) -> DisplaySet {
    let mut data = presentation(canvas, 0, EPOCH_START, (0, 0), &[]);
    data.extend(segment(END, &[]));
    DisplaySet { pts: 0, data }
}

/// Two objects (one fragmented, one forced and cropped) at frame 5,
/// cleared at 10, shown again at 12 with a new palette alone.
pub(crate) fn clean_sets(canvas: Canvas) -> Vec<DisplaySet> {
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
pub(crate) fn damaged_sets(canvas: Canvas) -> Vec<DisplaySet> {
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
pub(crate) fn segments(data: &[u8]) -> Vec<&[u8]> {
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
pub(crate) fn sup(sets: &[DisplaySet]) -> Vec<u8> {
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

/// Our picture blended on black as RGB.
pub(crate) fn blend(picture: Option<&SubtitlePicture>, canvas: Canvas) -> Vec<u8> {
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
