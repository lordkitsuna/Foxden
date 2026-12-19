//! `PgsDecoder`: ffmpeg's `pgssub` decoder (`pgssubdec.c`): HDMV
//! presentation graphics into RGBA bitmaps on the presentation canvas.
//! Packets are runs of segments (a display set, or one segment as the
//! `.sup` demuxer gives them); the decoder keeps palettes and objects
//! between packets and gives a picture at each end segment. Damaged
//! input is handled as ffmpeg handles it without `-err_detect explode`.

use std::ops::ControlFlow;

use crate::subtitles::subtitle_picture::SubtitleBitmap;
use crate::subtitles::subtitle_picture::SubtitlePicture;

const PALETTE_SEGMENT: u8 = 0x14;
const OBJECT_SEGMENT: u8 = 0x15;
const PRESENTATION_SEGMENT: u8 = 0x16;
const END_SEGMENT: u8 = 0x80;
// Palettes and objects an epoch holds, objects a presentation shows.
const MAX_PALETTES: usize = 8;
const MAX_OBJECTS: usize = 64;
const MAX_OBJECT_REFERENCES: u8 = 2;
/// `AV_INPUT_BUFFER_PADDING_SIZE`, added to every run-length buffer.
const INPUT_PADDING: usize = 64;
/// The largest object decoded, in pixels: a UHD Blu-ray's are at most
/// 3840 by 2160. ffmpeg allows any that fits its canvas (up to about 2^29
/// pixels, gigabytes once in colour); larger ones are skipped here.
const MAX_OBJECT_PIXELS: u64 = 4096 * 4096;
/// libavutil's allocation limit (`max_alloc_size`, `INT_MAX`).
const MAX_ALLOCATION: usize = 0x7FFF_FFFF;
/// Canvases up to this height take BT.601 palettes, taller BT.709.
const STANDARD_DEFINITION_HEIGHT: u32 = 576;
/// libavutil's `colorspace.h` fixed point.
const SCALE_BITS: u32 = 10;
const ONE_HALF: i32 = 1 << (SCALE_BITS - 1);

/// `FIX(x)`.
#[expect(
    clippy::cast_possible_truncation,
    reason = "the constants are small and positive, truncated as in C"
)]
const fn fix(value: f64) -> i32 {
    (value * (1 << SCALE_BITS) as f64 + 0.5) as i32
}

/// An object a presentation shows.
#[derive(Debug)]
struct ObjectReference {
    id: u16,
    forced: bool,
    x: u32,
    y: u32,
}

/// The last presentation segment.
#[derive(Debug, Default)]
struct Presentation {
    palette_id: u8,
    objects: Vec<ObjectReference>,
    pts: Option<i64>,
}

/// An object (bitmap) of the epoch, in run-length form.
#[derive(Debug, Default)]
struct Object {
    id: u16,
    width: u32,
    height: u32,
    /// `None` until a first fragment arrives (and after a new epoch).
    rle: Option<Vec<u8>>,
    /// Bytes still to come in later fragments.
    remaining: usize,
}

/// A palette, its colours as R, G, B, A.
#[derive(Debug)]
struct Palette {
    id: u8,
    colours: Box<[[u8; 4]; 256]>,
}

/// Bytes as ffmpeg's unchecked reads see them: a segment's reads run on
/// into the rest of the packet, and past the end come zeros (the
/// buffers' padding).
struct PaddedReader<'data> {
    bytes: &'data [u8],
    at: usize,
    end: usize,
}

impl PaddedReader<'_> {
    fn byte(&mut self) -> u8 {
        let byte = self.bytes.get(self.at).copied().unwrap_or(0);
        self.at += 1;
        byte
    }

    fn be16(&mut self) -> u16 {
        u16::from_be_bytes([self.byte(), self.byte()])
    }

    fn be24(&mut self) -> u32 {
        u32::from_be_bytes([0, self.byte(), self.byte(), self.byte()])
    }

    fn skip(&mut self, count: usize) {
        self.at += count;
    }

    /// `buf_end - buf`.
    fn left(&self) -> isize {
        let signed = |value: usize| isize::try_from(value).unwrap_or(isize::MAX);
        signed(self.end) - signed(self.at)
    }

    fn take(&mut self, count: usize) -> Vec<u8> {
        let mut bytes = vec![0; count];
        let start = self.at.min(self.bytes.len());
        let available = &self.bytes[start..self.bytes.len().min(start + count)];
        bytes[..available.len()].copy_from_slice(available);
        self.at += count;
        bytes
    }
}

/// The decoder of one PGS stream.
#[derive(Debug, Default)]
pub struct PgsDecoder {
    canvas_width: u32,
    canvas_height: u32,
    presentation: Presentation,
    /// Palette slots: the first `palette_count` are the epoch's; reused
    /// slots keep their old colours, as in ffmpeg.
    palettes: Vec<Palette>,
    palette_count: usize,
    /// Object slots, the first `object_count` the epoch's.
    objects: Vec<Object>,
    object_count: usize,
}

impl PgsDecoder {
    /// A decoder before any packet: no canvas, palettes or objects.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Decodes one packet at `pts`; the picture its end segment shows,
    /// if it has one (and its palette is known).
    pub fn decode(&mut self, packet: &[u8], pts: Option<i64>) -> Option<SubtitlePicture> {
        if packet.len() < 3 {
            return None;
        }
        let mut picture = None;
        // ffmpeg's `sub->pts`: an end segment rewrites it (to its
        // picture's time, or 0 when it fails), and later segments of the
        // packet see that.
        let mut packet_pts = pts;
        let mut at = 0;
        while at < packet.len() {
            let mut header = PaddedReader {
                bytes: packet,
                at,
                end: packet.len(),
            };
            let kind = header.byte();
            let length = usize::from(header.be16());
            at = header.at;
            // A header running past the end leaves less than nothing.
            if kind != END_SEGMENT && (at > packet.len() || length > packet.len() - at) {
                break;
            }
            let mut segment = PaddedReader {
                bytes: packet,
                at,
                end: at + length,
            };
            match kind {
                PALETTE_SEGMENT => self.palette_segment(&mut segment),
                OBJECT_SEGMENT => {
                    if self.object_segment(&mut segment, length).is_break() {
                        // ffmpeg returns ENOMEM: the packet ends there
                        // and gives nothing.
                        return None;
                    }
                }
                PRESENTATION_SEGMENT => self.presentation_segment(&mut segment, packet_pts),
                // A second end after a picture is skipped; after a
                // failed end it is tried again.
                END_SEGMENT if picture.is_none() => {
                    picture = self.end_segment(packet_pts);
                    packet_pts = picture.as_ref().map_or(Some(0), |shown| shown.pts);
                }
                // Windows add nothing; unknown segments are skipped.
                _ => {}
            }
            at += length;
        }
        picture
    }

    /// A new epoch: objects and palettes are forgotten.
    fn flush(&mut self) {
        for object in &mut self.objects {
            object.rle = None;
            object.remaining = 0;
        }
        self.object_count = 0;
        self.palette_count = 0;
    }

    fn presentation_segment(&mut self, segment: &mut PaddedReader<'_>, pts: Option<i64>) {
        let width = u32::from(segment.be16());
        let height = u32::from(segment.be16());
        self.presentation.pts = pts;
        // `ff_set_dimensions` (`av_image_check_size2` without a pixel
        // format): an invalid size becomes 0x0 and ends the segment.
        let stride = 8 * u64::from(width) + 128 * 8;
        let limit = u64::from(i32::MAX.unsigned_abs());
        if width == 0 || height == 0 || stride * (u64::from(height) + 128) >= limit {
            (self.canvas_width, self.canvas_height) = (0, 0);
            return;
        }
        (self.canvas_width, self.canvas_height) = (width, height);
        // Frame rate, then the composition number.
        segment.skip(1 + 2);
        if segment.byte() >> 6 != 0 {
            self.flush();
        }
        // The palette update flag.
        segment.skip(1);
        self.presentation.palette_id = segment.byte();
        let count = segment.byte().min(MAX_OBJECT_REFERENCES);
        self.presentation.objects.clear();
        for _ in 0..count {
            if segment.left() < 8 {
                return;
            }
            let id = segment.be16();
            // The window.
            segment.skip(1);
            let flags = segment.byte();
            let mut x = u32::from(segment.be16());
            let mut y = u32::from(segment.be16());
            if flags & 0x80 != 0 {
                // The cropping rectangle, which ffmpeg does not apply.
                segment.skip(8);
            }
            if x > self.canvas_width || y > self.canvas_height {
                (x, y) = (0, 0);
            }
            self.presentation.objects.push(ObjectReference {
                id,
                forced: flags & 0x40 != 0,
                x,
                y,
            });
        }
    }

    fn palette_segment(&mut self, segment: &mut PaddedReader<'_>) {
        let id = segment.byte();
        let slot = match self.palettes[..self.palette_count]
            .iter()
            .position(|palette| palette.id == id)
        {
            Some(slot) => slot,
            None if self.palette_count >= MAX_PALETTES => return,
            None => {
                if self.palette_count == self.palettes.len() {
                    self.palettes.push(Palette {
                        id,
                        colours: Box::new([[0; 4]; 256]),
                    });
                }
                self.palettes[self.palette_count].id = id;
                self.palette_count += 1;
                self.palette_count - 1
            }
        };
        // The version.
        segment.skip(1);
        let bt709 = self.canvas_height == 0 || self.canvas_height > STANDARD_DEFINITION_HEIGHT;
        while segment.left() > 0 {
            let index = usize::from(segment.byte());
            let luma = segment.byte();
            let red_difference = segment.byte();
            let blue_difference = segment.byte();
            let alpha = segment.byte();
            let [red, green, blue] = limited_to_rgb(luma, blue_difference, red_difference, bt709);
            self.palettes[slot].colours[index] = [red, green, blue, alpha];
        }
    }

    /// An object segment; `Break` when ffmpeg runs out of memory for it.
    fn object_segment(&mut self, segment: &mut PaddedReader<'_>, length: usize) -> ControlFlow<()> {
        let Some(mut size) = length.checked_sub(4).filter(|size| *size > 0) else {
            return ControlFlow::Continue(());
        };
        let id = segment.be16();
        let slot = match self.objects[..self.object_count]
            .iter()
            .position(|object| object.id == id)
        {
            Some(slot) => slot,
            None if self.object_count >= MAX_OBJECTS => return ControlFlow::Continue(()),
            None => {
                if self.object_count == self.objects.len() {
                    self.objects.push(Object::default());
                }
                self.objects[self.object_count].id = id;
                self.object_count += 1;
                self.object_count - 1
            }
        };
        // The version.
        segment.skip(1);
        let first = segment.byte() & 0x80 != 0;
        let (canvas_width, canvas_height) = (self.canvas_width, self.canvas_height);
        let object = &mut self.objects[slot];
        if !first {
            if size <= object.remaining {
                let more = segment.take(size);
                if let Some(rle) = &mut object.rle {
                    rle.extend_from_slice(&more);
                }
                object.remaining -= size;
            }
            return ControlFlow::Continue(());
        }
        let Some(rest) = size.checked_sub(7).filter(|rest| *rest > 0) else {
            return ControlFlow::Continue(());
        };
        size = rest;
        // The stored length counts the width and height; below 4 it
        // wraps, as the C unsigned does.
        let length = usize::try_from(segment.be24().wrapping_sub(4)).unwrap_or(usize::MAX);
        if size > length {
            return ControlFlow::Continue(());
        }
        let width = u32::from(segment.be16());
        let height = u32::from(segment.be16());
        // An object too large leaves its earlier version in place.
        if canvas_width < width || canvas_height < height || width == 0 || height == 0 {
            return ControlFlow::Continue(());
        }
        object.width = width;
        object.height = height;
        // `av_fast_padded_malloc` fails past the allocation limit, and
        // the object is left without data.
        if length.saturating_add(INPUT_PADDING) > MAX_ALLOCATION {
            object.rle = None;
            object.remaining = 0;
            return ControlFlow::Break(());
        }
        object.rle = Some(segment.take(size));
        object.remaining = length - size;
        ControlFlow::Continue(())
    }

    fn end_segment(&mut self, pts: Option<i64>) -> Option<SubtitlePicture> {
        let mut picture = SubtitlePicture {
            pts: self.presentation.pts.take().or(pts),
            start_ms: 0,
            end_ms: u32::MAX,
            canvas_width: self.canvas_width,
            canvas_height: self.canvas_height,
            bitmaps: Vec::new(),
        };
        if self.presentation.objects.is_empty() {
            return Some(picture);
        }
        // A missing palette (a damaged stream) gives no picture at all.
        let palette = self.palettes[..self.palette_count]
            .iter()
            .find(|palette| palette.id == self.presentation.palette_id)?;
        for reference in &self.presentation.objects {
            let Some(object) = self.objects[..self.object_count]
                .iter()
                .find(|object| object.id == reference.id)
            else {
                continue;
            };
            let Some(rle) = &object.rle else {
                continue;
            };
            let Some(indexes) = decode_rle(rle, object.width, object.height) else {
                continue;
            };
            let mut rgba = Vec::with_capacity(indexes.len() * 4);
            for index in indexes {
                rgba.extend_from_slice(&palette.colours[usize::from(index)]);
            }
            picture.bitmaps.push(SubtitleBitmap {
                x: reference.x,
                y: reference.y,
                width: object.width,
                height: object.height,
                rgba,
                forced: reference.forced,
            });
        }
        Some(picture)
    }
}

/// `decode_rle`: palette indexes of a `width` by `height` object, `None`
/// when the data runs out first. Reads past the data give zeros: ffmpeg
/// reads its buffer's zeroed padding there, except for an object still
/// missing fragments, whose unfilled bytes may hold an earlier object's
/// data (a damaged stream; not reproduced). Objects past
/// [`MAX_OBJECT_PIXELS`] give `None` too.
fn decode_rle(data: &[u8], width: u32, height: u32) -> Option<Vec<u8>> {
    let area = u64::from(width) * u64::from(height);
    if area > MAX_OBJECT_PIXELS {
        return None;
    }
    let area = usize::try_from(area).ok()?;
    let mut pixels = vec![0; area];
    let mut count = 0;
    let mut lines = 0;
    let mut reader = PaddedReader {
        bytes: data,
        at: 0,
        end: data.len(),
    };
    while reader.left() > 0 && lines < height {
        let mut colour = reader.byte();
        let mut run = 1;
        if colour == 0 {
            let flags = reader.byte();
            run = usize::from(flags & 0x3F);
            if flags & 0x40 != 0 {
                run = (run << 8) + usize::from(reader.byte());
            }
            colour = if flags & 0x80 != 0 { reader.byte() } else { 0 };
        }
        if run > 0 && count + run <= area {
            pixels[count..count + run].fill(colour);
            count += run;
        } else if run == 0 {
            lines += 1;
        }
    }
    (count >= area).then_some(pixels)
}

/// `YUV_TO_RGB1_CCIR` (BT.601) or `YUV_TO_RGB1_CCIR_BT709`, then
/// `YUV_TO_RGB2_CCIR`: a limited range colour in full range RGB.
fn limited_to_rgb(luma: u8, blue_difference: u8, red_difference: u8, bt709: bool) -> [u8; 3] {
    let blue_difference = i32::from(blue_difference) - 128;
    let red_difference = i32::from(red_difference) - 128;
    let chroma = |value: f64| fix(value * 255.0 / 224.0);
    let (red_add, green_add, blue_add) = if bt709 {
        (
            ONE_HALF + chroma(1.5747) * red_difference,
            ONE_HALF - chroma(0.1873) * blue_difference - chroma(0.4682) * red_difference,
            ONE_HALF + chroma(1.8556) * blue_difference,
        )
    } else {
        (
            chroma(1.402) * red_difference + ONE_HALF,
            -chroma(0.34414) * blue_difference - chroma(0.71414) * red_difference + ONE_HALF,
            chroma(1.772) * blue_difference + ONE_HALF,
        )
    };
    let luma = (i32::from(luma) - 16) * fix(255.0 / 219.0);
    let clamp =
        |value: i32| u8::try_from((value >> SCALE_BITS).clamp(0, 255)).expect("clamped to a byte");
    [
        clamp(luma + red_add),
        clamp(luma + green_add),
        clamp(luma + blue_add),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A segment.
    fn segment(kind: u8, payload: &[u8]) -> Vec<u8> {
        let mut data = vec![kind];
        data.extend_from_slice(&u16::try_from(payload.len()).expect("short").to_be_bytes());
        data.extend_from_slice(payload);
        data
    }

    /// A 64x36 epoch start showing object 0 at (8, 8) with palette 0.
    fn presentation(objects: u8) -> Vec<u8> {
        let mut payload = vec![0, 64, 0, 36, 0x10, 0, 1, 0x80, 0, 0, objects];
        if objects > 0 {
            payload.extend_from_slice(&[0, 0, 0, 0x40, 0, 8, 0, 8]);
        }
        segment(PRESENTATION_SEGMENT, &payload)
    }

    /// White, then black, both opaque.
    fn palette() -> Vec<u8> {
        segment(
            PALETTE_SEGMENT,
            &[0, 0, 1, 235, 128, 128, 255, 2, 16, 128, 128, 255],
        )
    }

    /// Object 0, 4x2, `rle` in fragments of `split` bytes.
    fn object(rle: &[u8], split: usize) -> Vec<u8> {
        let length = u32::try_from(rle.len() + 4).expect("short").to_be_bytes();
        let mut first = vec![0, 0, 0, 0xC0, length[1], length[2], length[3], 0, 4, 0, 2];
        first.extend_from_slice(&rle[..split]);
        let mut data = segment(OBJECT_SEGMENT, &first);
        if split < rle.len() {
            let mut rest = vec![0, 0, 0, 0x40];
            rest.extend_from_slice(&rle[split..]);
            data.extend(segment(OBJECT_SEGMENT, &rest));
        }
        data
    }

    const RLE: [u8; 12] = [1, 1, 2, 2, 0, 0, 2, 2, 1, 1, 0, 0];
    const WHITE: [u8; 4] = [255, 255, 255, 255];
    const BLACK: [u8; 4] = [0, 0, 0, 255];

    fn display_set(split: usize) -> Vec<u8> {
        let mut data = presentation(1);
        data.extend(palette());
        data.extend(object(&RLE, split));
        data.extend(segment(END_SEGMENT, &[]));
        data
    }

    #[test]
    fn display_sets_give_placed_bitmaps() {
        let mut decoder = PgsDecoder::new();
        let picture = decoder
            .decode(&display_set(RLE.len()), Some(900))
            .expect("picture");
        assert_eq!(picture.pts, Some(900));
        assert_eq!((picture.canvas_width, picture.canvas_height), (64, 36));
        let [bitmap] = picture.bitmaps.as_slice() else {
            panic!("one bitmap: {picture:?}");
        };
        assert_eq!(
            (bitmap.x, bitmap.y, bitmap.width, bitmap.height),
            (8, 8, 4, 2)
        );
        assert!(bitmap.forced);
        let expected: Vec<u8> = [WHITE, WHITE, BLACK, BLACK, BLACK, BLACK, WHITE, WHITE].concat();
        assert_eq!(bitmap.rgba, expected);
        // A clearing set: no objects.
        let mut clear = presentation(0);
        clear.extend(segment(END_SEGMENT, &[]));
        let cleared = decoder.decode(&clear, Some(1800)).expect("cleared");
        assert!(cleared.bitmaps.is_empty());
    }

    #[test]
    fn fragments_and_single_segments_decode_alike() {
        let whole = PgsDecoder::new().decode(&display_set(RLE.len()), Some(0));
        let mut fragmented = PgsDecoder::new();
        assert_eq!(fragmented.decode(&display_set(5), Some(0)), whole);
        // One segment per packet, as the `.sup` demuxer gives them; the
        // picture keeps the presentation's time.
        let mut single = PgsDecoder::new();
        let mut picture = None;
        let data = display_set(5);
        let mut at = 0;
        while at < data.len() {
            let length = usize::from(u16::from_be_bytes([data[at + 1], data[at + 2]]));
            let time = if at == 0 { 0 } else { 7 };
            picture = picture.or(single.decode(&data[at..at + 3 + length], Some(time)));
            at += 3 + length;
        }
        assert_eq!(picture, whole);
    }

    #[test]
    fn damage_is_skipped_as_ffmpeg_skips_it() {
        // Too little run-length data: the object is left out.
        let mut short = presentation(1);
        short.extend(palette());
        short.extend(object(&RLE[..8], 8));
        short.extend(segment(END_SEGMENT, &[]));
        let picture = PgsDecoder::new().decode(&short, Some(0)).expect("picture");
        assert!(picture.bitmaps.is_empty());
        // No palette: no picture.
        let mut unpainted = presentation(1);
        unpainted.extend(object(&RLE, RLE.len()));
        unpainted.extend(segment(END_SEGMENT, &[]));
        assert_eq!(PgsDecoder::new().decode(&unpainted, Some(0)), None);
    }

    #[test]
    fn long_runs_and_transparent_runs() {
        // A 300-pixel run of colour 1 (`0x40 | 0x80` form), line end.
        assert_eq!(
            decode_rle(&[0, 0xC1, 0x2C, 1, 0, 0], 300, 1),
            Some(vec![1; 300])
        );
        // A run of transparent 0s, then colour 3 once.
        assert_eq!(decode_rle(&[0, 3, 3, 0, 0], 4, 1), Some(vec![0, 0, 0, 3]));
        assert_eq!(
            decode_rle(&[0, 0x7F, 0xFF], 20_000, 20_000),
            None,
            "past the largest object, nothing is allocated"
        );
    }
}
