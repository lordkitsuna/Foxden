//! `VobSubDecoder`: ffmpeg's `dvdsub` decoder (`dvdsubdec.c`): DVD
//! subpicture units (SPUs) into RGBA bitmaps. The palette and canvas
//! come from the track's `.idx`-style private data (`palette:`,
//! `size:`); an SPU split over several packets is put back together.
//! Damaged input is handled as ffmpeg handles it without
//! `-err_detect explode`.

use crate::subtitles::subtitle_picture::SubtitleBitmap;
use crate::subtitles::subtitle_picture::SubtitlePicture;

/// The largest SPU put back together from packets (`ctx->buf`).
const MAX_SPU: usize = 0x10000;
/// The most pixels decoded for one packet: two bitmaps of the largest size
/// (4096 by 4096, the 12-bit coordinates' limit). Each control sequence
/// may decode a bitmap again, from the same few bytes, so a 64 KiB
/// packet could otherwise ask for thousands of them; DVDs use one.
const MAX_PIXELS_PER_SPU: usize = 2 * 4096 * 4096;
/// libavutil's `colorspace.h` fixed point.
const SCALE_BITS: u32 = 10;
const ONE_HALF: i32 = 1 << (SCALE_BITS - 1);
/// Grey levels of white for 1 to 4 opaque colours (`guess_palette`).
const LEVELS: [[u32; 4]; 4] = [
    [0xFF, 0, 0, 0],
    [0x00, 0xFF, 0, 0],
    [0x00, 0x80, 0xFF, 0],
    [0x00, 0x55, 0xAA, 0xFF],
];
/// The colour `guess_palette` shades.
const SUBTITLE_COLOUR: u32 = 0x00FF_FFFF;

/// `FIX(x)`.
#[expect(
    clippy::cast_possible_truncation,
    reason = "the constants are small and positive, truncated as in C"
)]
const fn fix(value: f64) -> i32 {
    (value * (1 << SCALE_BITS) as f64 + 0.5) as i32
}

/// What decoding one SPU gives (`decode_dvd_subtitles`).
enum SpuOutcome {
    /// The SPU runs on in later packets (`EAGAIN`).
    Incomplete,
    /// Damage: no subtitle, and the reassembly buffer is dropped.
    Failed,
    /// A packet ffmpeg discards, keeping the reassembly buffer.
    Discarded,
    /// A bitmap of palette indexes and its colours.
    Bitmap(Spu),
}

/// A decoded SPU before cropping.
struct Spu {
    x: u32,
    y: u32,
    width: usize,
    height: usize,
    indexes: Vec<u8>,
    /// R, G, B, A of each index.
    colours: Vec<[u8; 4]>,
    /// A menu SPU (`0x00`) as of the bitmap: forced.
    forced: bool,
    /// A menu command anywhere in the SPU: not cropped.
    menu: bool,
    start_ms: u32,
    end_ms: u32,
}

/// The decoder of one VobSub stream.
#[derive(Debug)]
pub struct VobSubDecoder {
    /// The track's palette (`0xRRGGBB`), when its private data has one.
    palette: Option<[u32; 16]>,
    canvas_width: u32,
    canvas_height: u32,
    /// Palette indexes and alphas of the four colours, kept between
    /// SPUs as ffmpeg keeps them (alpha has 256 for HD SPUs).
    colour_map: [u8; 4],
    alpha: Box<[u8; 256]>,
    /// The colours the last bitmap used.
    used: Box<[bool; 256]>,
    /// An SPU being put back together.
    pending: Vec<u8>,
}

impl VobSubDecoder {
    /// A decoder for a track with `private` data (Matroska
    /// `CodecPrivate`, the `.idx` header); `None` when its `size:` is
    /// invalid, where ffmpeg fails to open the decoder.
    #[must_use]
    pub fn new(private: &[u8]) -> Option<Self> {
        let mut decoder = Self {
            palette: None,
            canvas_width: 0,
            canvas_height: 0,
            colour_map: [0; 4],
            alpha: Box::new([0; 256]),
            used: Box::new([false; 256]),
            pending: Vec::new(),
        };
        // The text up to its first NUL, line by line.
        let end = private
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(private.len());
        let text = &private[..end];
        let mut at = 0;
        while at < text.len() {
            let line = &text[at..];
            if let Some(rest) = line.strip_prefix(b"palette:") {
                decoder.palette = Some(parse_palette(rest));
            } else if let Some(rest) = line.strip_prefix(b"size:")
                && let Some((width, height)) = parse_size(rest)
            {
                // `ff_set_dimensions`.
                let valid = |side: i64| side > 0 && side <= i64::from(i32::MAX);
                let stride = 8 * width + 128 * 8;
                if !valid(width)
                    || !valid(height)
                    || stride >= i64::from(i32::MAX)
                    || stride.checked_mul(height + 128)? >= i64::from(i32::MAX)
                {
                    return None;
                }
                decoder.canvas_width = u32::try_from(width).ok()?;
                decoder.canvas_height = u32::try_from(height).ok()?;
            }
            let line_length = line
                .iter()
                .position(|byte| matches!(byte, b'\n' | b'\r'))
                .unwrap_or(line.len());
            at += line_length;
            while at < text.len() && matches!(text[at], b'\n' | b'\r') {
                at += 1;
            }
        }
        Some(decoder)
    }

    /// Decodes one packet at `pts`: the picture of the SPU it completes,
    /// if any. The canvas is the track's `size:` (0x0 without one, where
    /// ffmpeg's CLI takes the video's size).
    ///
    /// # Panics
    /// Never: SPU sides are 12-bit numbers.
    pub fn decode(&mut self, packet: &[u8], pts: Option<i64>) -> Option<SubtitlePicture> {
        // `avcodec_decode_subtitle2` does not call the decoder for empty
        // packets.
        if packet.is_empty() {
            return None;
        }
        let appended = !self.pending.is_empty();
        let outcome = if appended {
            if packet.len() >= MAX_SPU - self.pending.len() {
                self.pending.clear();
                return None;
            }
            self.pending.extend_from_slice(packet);
            let data = std::mem::take(&mut self.pending);
            let outcome = self.decode_spu(&data);
            self.pending = data;
            outcome
        } else {
            self.decode_spu(packet)
        };
        let spu = match outcome {
            SpuOutcome::Incomplete => {
                if !appended {
                    if packet.len() >= MAX_SPU {
                        return None;
                    }
                    self.pending.extend_from_slice(packet);
                }
                return None;
            }
            SpuOutcome::Failed => {
                self.pending.clear();
                return None;
            }
            SpuOutcome::Discarded => return None,
            SpuOutcome::Bitmap(spu) => spu,
        };
        let spu = if spu.menu {
            spu
        } else {
            // Ordinary subtitles are cropped to what they draw; nothing
            // drawn is no subtitle (and keeps the buffer, as ffmpeg does).
            crop(spu, &self.used)?
        };
        self.pending.clear();
        let mut rgba = Vec::with_capacity(spu.indexes.len() * 4);
        for index in &spu.indexes {
            rgba.extend_from_slice(&spu.colours[usize::from(*index)]);
        }
        let to_u32 = |value: usize| u32::try_from(value).expect("SPU sides are 12 bits");
        Some(SubtitlePicture {
            pts,
            start_ms: spu.start_ms,
            end_ms: spu.end_ms,
            canvas_width: self.canvas_width,
            canvas_height: self.canvas_height,
            bitmaps: vec![SubtitleBitmap {
                x: spu.x,
                y: spu.y,
                width: to_u32(spu.width),
                height: to_u32(spu.height),
                rgba,
                forced: spu.forced,
            }],
        })
    }

    /// `decode_dvd_subtitles`.
    #[allow(
        clippy::too_many_lines,
        reason = "one control sequence loop, as ffmpeg's"
    )]
    fn decode_spu(&mut self, data: &[u8]) -> SpuOutcome {
        if data.len() < 10 {
            return SpuOutcome::Failed;
        }
        let length = data.len();
        let big_offsets = read_be16(data, 0) == 0;
        let offset_size = if big_offsets { 4 } else { 2 };
        let read_offset = |at: usize| -> i64 {
            if big_offsets {
                // An `int` in C: 32-bit values wrap negative.
                i64::from(read_be32(data, at).cast_signed())
            } else {
                i64::from(read_be16(data, at))
            }
        };
        let size = if big_offsets {
            i64::from(read_be32(data, 2))
        } else {
            i64::from(read_be16(data, 0))
        };
        let first = if big_offsets {
            read_be32(data, 6).cast_signed()
        } else {
            i32::from(read_be16(data, 2))
        };
        let mut command_at = i64::from(first);
        let limit = i64::try_from(length).unwrap_or(i64::MAX) - 2 - offset_size;
        if command_at < 0 || command_at > limit {
            // `cmd_pos > size` compares as unsigned in C.
            if u64::from(first.cast_unsigned()) > u64::try_from(size).unwrap_or(0) {
                return SpuOutcome::Discarded;
            }
            return SpuOutcome::Incomplete;
        }
        let mut spu: Option<Spu> = None;
        let mut start_ms = 0;
        let mut end_ms = 0;
        let mut menu = false;
        let mut eight_bit = false;
        let mut yuv_palette: Option<usize> = None;
        let mut pixels_decoded = 0_usize;
        while command_at > 0 && command_at < limit {
            let sequence = usize::try_from(command_at).expect("positive");
            let date = u32::from(read_be16(data, sequence));
            let next = read_offset(sequence + 2);
            let mut at = sequence + 2 + usize::try_from(offset_size).expect("small");
            let mut offsets: [i64; 2] = [-1, -1];
            let (mut x1, mut y1, mut x2, mut y2) = (0_i64, 0_i64, 0_i64, 0_i64);
            while at < length {
                let command = data[at];
                at += 1;
                let left = length - at;
                match command {
                    0x00 => menu = true,
                    0x01 => start_ms = (date << 10) / 90,
                    0x02 => end_ms = (date << 10) / 90,
                    0x03 | 0x04 => {
                        if left < 2 {
                            return SpuOutcome::Failed;
                        }
                        let nibbles = [
                            data[at + 1] & 0x0F,
                            data[at + 1] >> 4,
                            data[at] & 0x0F,
                            data[at] >> 4,
                        ];
                        if command == 0x03 {
                            self.colour_map = nibbles;
                        } else {
                            self.alpha[..4].copy_from_slice(&nibbles);
                        }
                        at += 2;
                    }
                    0x05 | 0x85 => {
                        if left < 6 {
                            return SpuOutcome::Failed;
                        }
                        let byte = |offset: usize| i64::from(data[at + offset]);
                        x1 = (byte(0) << 4) | (byte(1) >> 4);
                        x2 = ((byte(1) & 0x0F) << 8) | byte(2);
                        y1 = (byte(3) << 4) | (byte(4) >> 4);
                        y2 = ((byte(4) & 0x0F) << 8) | byte(5);
                        if command & 0x80 != 0 {
                            eight_bit = true;
                        }
                        at += 6;
                    }
                    0x06 => {
                        if left < 4 {
                            return SpuOutcome::Failed;
                        }
                        offsets = [
                            i64::from(read_be16(data, at)),
                            i64::from(read_be16(data, at + 2)),
                        ];
                        at += 4;
                    }
                    0x86 => {
                        if left < 8 {
                            return SpuOutcome::Failed;
                        }
                        offsets = [
                            i64::from(read_be32(data, at)),
                            i64::from(read_be32(data, at + 4)),
                        ];
                        at += 8;
                    }
                    0x83 => {
                        if left < 768 {
                            return SpuOutcome::Failed;
                        }
                        yuv_palette = Some(at);
                        at += 768;
                    }
                    0x84 => {
                        if left < 256 {
                            return SpuOutcome::Failed;
                        }
                        for (alpha, value) in self.alpha.iter_mut().zip(&data[at..at + 256]) {
                            *alpha = 0xFF - value;
                        }
                        at += 256;
                    }
                    // 0xFF ends the commands, as does anything unknown.
                    _ => break,
                }
            }
            let whole = i64::try_from(length).unwrap_or(i64::MAX);
            if offsets.iter().any(|offset| *offset >= whole) {
                return SpuOutcome::Failed;
            }
            if offsets.iter().all(|offset| *offset >= 0) {
                let width = usize::try_from((x2 - x1 + 1).max(0)).expect("non-negative");
                let height = usize::try_from((y2 - y1 + 1).max(0)).expect("non-negative");
                if width > 0 && height > 1 {
                    pixels_decoded += width * height;
                    if pixels_decoded > MAX_PIXELS_PER_SPU {
                        return SpuOutcome::Failed;
                    }
                    self.used.fill(false);
                    let mut indexes = vec![0; width * height];
                    // Even lines from the first field, odd from the second.
                    for (field, offset) in offsets.iter().enumerate() {
                        let start = usize::try_from(*offset).expect("non-negative");
                        let lines = (height + 1 - field) / 2;
                        let decoded = decode_field(
                            &mut indexes[field * width..],
                            width,
                            lines,
                            &mut self.used,
                            data.get(start..).unwrap_or_default(),
                            eight_bit,
                        );
                        if !decoded {
                            return SpuOutcome::Failed;
                        }
                    }
                    let colours = if eight_bit {
                        let Some(palette) = yuv_palette else {
                            return SpuOutcome::Failed;
                        };
                        let mut colours = Vec::with_capacity(256);
                        for index in 0..256 {
                            let entry = &data[palette + index * 3..palette + index * 3 + 3];
                            let [red, green, blue] = limited_to_rgb(entry[0], entry[2], entry[1]);
                            colours.push([red, green, blue, self.alpha[index]]);
                        }
                        colours
                    } else {
                        self.guess_palette().to_vec()
                    };
                    spu = Some(Spu {
                        x: u32::try_from(x1).expect("12 bits"),
                        y: u32::try_from(y1).expect("12 bits"),
                        width,
                        height,
                        indexes,
                        colours,
                        forced: menu,
                        menu,
                        start_ms,
                        end_ms,
                    });
                }
            }
            if next <= command_at {
                break;
            }
            command_at = next;
        }
        match spu {
            Some(mut spu) => {
                // Later sequences' times and menu command still count
                // (the forced flag is the bitmap's).
                spu.start_ms = start_ms;
                spu.end_ms = end_ms;
                spu.menu = menu;
                SpuOutcome::Bitmap(spu)
            }
            None => SpuOutcome::Failed,
        }
    }

    /// `guess_palette`: the four colours, from the track's palette or
    /// as shades of white.
    fn guess_palette(&self) -> [[u8; 4]; 4] {
        let alpha = |index: usize| {
            u8::try_from((u32::from(self.alpha[index]) * 17) & 0xFF).expect("masked")
        };
        let rgba = |colour: u32, alpha: u8| {
            let [_, red, green, blue] = colour.to_be_bytes();
            [red, green, blue, alpha]
        };
        let mut colours = [[0; 4]; 4];
        if let Some(palette) = &self.palette {
            for (index, colour) in colours.iter_mut().enumerate() {
                *colour = rgba(
                    palette[usize::from(self.colour_map[index] & 0x0F)],
                    alpha(index),
                );
            }
            return colours;
        }
        let mut seen = [false; 16];
        let mut opaque = 0;
        for index in 0..4 {
            let entry = usize::from(self.colour_map[index]);
            if self.alpha[index] != 0 && !seen[entry] {
                seen[entry] = true;
                opaque += 1;
            }
        }
        if opaque == 0 {
            return colours;
        }
        // Each entry's first index, 1-based (`color_used`).
        let mut first = [0_usize; 16];
        let mut level = 0;
        for index in 0..4 {
            if self.alpha[index] == 0 {
                continue;
            }
            let entry = usize::from(self.colour_map[index]);
            if first[entry] == 0 {
                let shade = LEVELS[opaque - 1][level];
                let channel =
                    |shift: u32| u8::try_from((((SUBTITLE_COLOUR >> shift) & 0xFF) * shade) >> 8);
                colours[index] = [
                    channel(16).expect("byte"),
                    channel(8).expect("byte"),
                    channel(0).expect("byte"),
                    alpha(index),
                ];
                first[entry] = index + 1;
                level += 1;
            } else {
                let [red, green, blue, _] = colours[first[entry] - 1];
                colours[index] = [red, green, blue, alpha(index)];
            }
        }
        colours
    }
}

/// `find_smallest_bounding_rectangle`: `spu` cropped to the pixels of
/// colours that are not transparent; `None` when every colour used is
/// transparent or nothing is drawn.
fn crop(spu: Spu, used: &[bool; 256]) -> Option<Spu> {
    let mut transparent = [false; 256];
    let mut all_transparent = true;
    for (index, colour) in spu.colours.iter().enumerate() {
        if colour[3] == 0 {
            transparent[index] = true;
        } else if used[index] {
            all_transparent = false;
        }
    }
    if all_transparent {
        return None;
    }
    let (width, height) = (spu.width, spu.height);
    let clear = |at: usize| transparent[usize::from(spu.indexes[at])];
    let row_clear = |row: usize| (0..width).all(|column| clear(row * width + column));
    let column_clear = |column: usize| (0..height).all(|row| clear(row * width + column));
    let mut top = 0;
    while top < height && row_clear(top) {
        top += 1;
    }
    if top == height {
        return None;
    }
    let mut bottom = height - 1;
    while bottom > 0 && row_clear(bottom) {
        bottom -= 1;
    }
    let mut left = 0;
    while left < width - 1 && column_clear(left) {
        left += 1;
    }
    let mut right = width - 1;
    while right > 0 && column_clear(right) {
        right -= 1;
    }
    // ffmpeg does not guard against an inverted rectangle; it cannot
    // happen once a pixel is drawn.
    let cropped_width = right + 1 - left;
    let cropped_height = bottom + 1 - top;
    let mut indexes = Vec::with_capacity(cropped_width * cropped_height);
    for row in top..=bottom {
        indexes.extend_from_slice(&spu.indexes[row * width + left..=row * width + right]);
    }
    let offset = |value: usize| u32::try_from(value).expect("12 bits");
    Some(Spu {
        x: spu.x + offset(left),
        y: spu.y + offset(top),
        width: cropped_width,
        height: cropped_height,
        indexes,
        ..spu
    })
}

/// Bits of an SPU field, zeros past its end (the buffer's padding).
struct BitReader<'data> {
    data: &'data [u8],
    bit: usize,
}

impl BitReader<'_> {
    fn bits(&mut self, count: usize) -> usize {
        let mut value = 0;
        for _ in 0..count {
            let byte = self.data.get(self.bit / 8).copied().unwrap_or(0);
            value = (value << 1) | usize::from((byte >> (7 - self.bit % 8)) & 1);
            self.bit += 1;
        }
        value
    }

    fn align(&mut self) {
        self.bit = self.bit.next_multiple_of(8);
    }
}

/// A run of one colour.
struct Run {
    length: RunLength,
    colour: u8,
}

enum RunLength {
    Pixels(usize),
    /// To the end of the line.
    RestOfLine,
}

/// `decode_rle` for one field: `lines` lines of `width` indexes, every
/// other line of `bitmap`; false on damage. Reads past the data give
/// zeros (a packet's padding; a reassembled SPU's leftover bytes of a
/// longer earlier one in ffmpeg, which only a damaged run reaches).
fn decode_field(
    bitmap: &mut [u8],
    width: usize,
    lines: usize,
    used: &mut [bool; 256],
    data: &[u8],
    eight_bit: bool,
) -> bool {
    if data.is_empty() || width == 0 || lines == 0 {
        return false;
    }
    let bit_length = data.len() * 8;
    let mut reader = BitReader { data, bit: 0 };
    let (mut x, mut y) = (0, 0);
    loop {
        if reader.bit > bit_length {
            return false;
        }
        let run = if eight_bit {
            run_8bit(&mut reader)
        } else {
            run_2bit(&mut reader)
        };
        let length = match run.length {
            RunLength::Pixels(length) if length > width - x => return false,
            RunLength::Pixels(length) => length,
            RunLength::RestOfLine => width - x,
        };
        let line = y * 2 * width;
        bitmap[line + x..line + x + length].fill(run.colour);
        used[usize::from(run.colour)] = true;
        x += length;
        if x >= width {
            y += 1;
            if y >= lines {
                return true;
            }
            x = 0;
            reader.align();
        }
    }
}

/// `decode_run_2bit`: nibbles until the value is long enough for its
/// length class.
fn run_2bit(reader: &mut BitReader<'_>) -> Run {
    let mut value = 0;
    let mut threshold = 1;
    while value < threshold && threshold <= 0x40 {
        value = (value << 4) | reader.bits(4);
        threshold <<= 2;
    }
    let colour = u8::try_from(value & 3).expect("two bits");
    let length = if value < 4 {
        RunLength::RestOfLine
    } else {
        RunLength::Pixels(value >> 2)
    };
    Run { length, colour }
}

/// `decode_run_8bit`.
fn run_8bit(reader: &mut BitReader<'_>) -> Run {
    let has_run = reader.bits(1) == 1;
    let wide = reader.bits(1) == 1;
    let colour = u8::try_from(reader.bits(if wide { 8 } else { 2 })).expect("eight bits");
    let length = if !has_run {
        RunLength::Pixels(1)
    } else if reader.bits(1) == 1 {
        match reader.bits(7) {
            0 => RunLength::RestOfLine,
            run => RunLength::Pixels(run + 9),
        }
    } else {
        RunLength::Pixels(reader.bits(3) + 2)
    };
    Run { length, colour }
}

/// `ff_dvdsub_parse_palette`: sixteen `strtoul(…, 16)` values, each
/// followed by commas and spaces.
fn parse_palette(text: &[u8]) -> [u32; 16] {
    let mut palette = [0; 16];
    let mut at = 0;
    for entry in &mut palette {
        let (value, length) = strtoul_hex(&text[at.min(text.len())..]);
        *entry = value;
        at += length;
        while at < text.len() && (text[at] == b',' || is_c_space(text[at])) {
            at += 1;
        }
    }
    palette
}

/// `strtoul(text, &end, 16)` as glibc reads it, truncated to 32 bits as
/// the `uint32_t` palette stores it: the value and the bytes taken (0
/// when there is no number).
fn strtoul_hex(text: &[u8]) -> (u32, usize) {
    let mut at = 0;
    while at < text.len() && is_c_space(text[at]) {
        at += 1;
    }
    let negative = at < text.len() && text[at] == b'-';
    if at < text.len() && matches!(text[at], b'+' | b'-') {
        at += 1;
    }
    let digits_from = |from: usize| {
        text[from.min(text.len())..]
            .iter()
            .take_while(|byte| byte.is_ascii_hexdigit())
            .count()
    };
    let rest = &text[at.min(text.len())..];
    if (rest.starts_with(b"0x") || rest.starts_with(b"0X")) && digits_from(at + 2) > 0 {
        at += 2;
    }
    let count = digits_from(at);
    if count == 0 {
        return (0, 0);
    }
    let mut value = 0_u64;
    let mut overflow = false;
    for byte in &text[at..at + count] {
        let digit = u64::from(char::from(*byte).to_digit(16).expect("hex digit"));
        match value
            .checked_mul(16)
            .and_then(|value| value.checked_add(digit))
        {
            Some(next) => value = next,
            None => overflow = true,
        }
    }
    let value = if overflow {
        u64::MAX
    } else if negative {
        value.wrapping_neg()
    } else {
        value
    };
    (
        u32::try_from(value & 0xFFFF_FFFF).expect("masked"),
        at + count,
    )
}

/// C's `isspace`: space, tab, newline, vertical tab, form feed, return.
fn is_c_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t'..=b'\r')
}

/// `sscanf(text, "%dx%d")` as glibc reads it: two decimal numbers
/// around an `x`, each clamped to 64 bits and kept to its low 32 (the
/// `int` it is stored in).
fn parse_size(text: &[u8]) -> Option<(i64, i64)> {
    let number = |text: &[u8]| -> Option<(i64, usize)> {
        let mut at = 0;
        while at < text.len() && is_c_space(text[at]) {
            at += 1;
        }
        let negative = at < text.len() && text[at] == b'-';
        if at < text.len() && matches!(text[at], b'+' | b'-') {
            at += 1;
        }
        let digits = text[at..]
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count();
        if digits == 0 {
            return None;
        }
        let mut value = 0_i64;
        for byte in &text[at..at + digits] {
            let digit = i64::from(byte - b'0');
            value = value
                .checked_mul(10)
                .and_then(|value| {
                    if negative {
                        value.checked_sub(digit)
                    } else {
                        value.checked_add(digit)
                    }
                })
                .unwrap_or(if negative { i64::MIN } else { i64::MAX });
        }
        let low = u32::try_from(value.rem_euclid(1 << 32)).expect("32 bits");
        Some((i64::from(low.cast_signed()), at + digits))
    };
    let (width, used) = number(text)?;
    let rest = text[used..].strip_prefix(b"x")?;
    let (height, _) = number(rest)?;
    Some((width, height))
}

/// `YUV_TO_RGB1_CCIR` (BT.601) and `YUV_TO_RGB2_CCIR`.
fn limited_to_rgb(luma: u8, blue_difference: u8, red_difference: u8) -> [u8; 3] {
    let blue_difference = i32::from(blue_difference) - 128;
    let red_difference = i32::from(red_difference) - 128;
    let chroma = |value: f64| fix(value * 255.0 / 224.0);
    let red_add = chroma(1.402) * red_difference + ONE_HALF;
    let green_add =
        -chroma(0.34414) * blue_difference - chroma(0.71414) * red_difference + ONE_HALF;
    let blue_add = chroma(1.772) * blue_difference + ONE_HALF;
    let luma = (i32::from(luma) - 16) * fix(255.0 / 219.0);
    let clamp =
        |value: i32| u8::try_from((value >> SCALE_BITS).clamp(0, 255)).expect("clamped to a byte");
    [
        clamp(luma + red_add),
        clamp(luma + green_add),
        clamp(luma + blue_add),
    ]
}

/// A big-endian `u16` at `at`, zeros past the end.
fn read_be16(data: &[u8], at: usize) -> u16 {
    let byte = |offset: usize| data.get(at + offset).copied().unwrap_or(0);
    u16::from_be_bytes([byte(0), byte(1)])
}

/// A big-endian `u32` at `at`, zeros past the end.
fn read_be32(data: &[u8], at: usize) -> u32 {
    let byte = |offset: usize| data.get(at + offset).copied().unwrap_or(0);
    u32::from_be_bytes([byte(0), byte(1), byte(2), byte(3)])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The private data ffmpeg's `dvdsub` encoder writes (shortened).
    const PRIVATE: &[u8] = b"# VobSub index file, v7 (do not modify this line!)\n\
        size: 64x36\n\
        palette: 000000, ffffff, 808080, ff0000, 00ff00, 0000ff, 000000, 000000, \
        000000, 000000, 000000, 000000, 000000, 000000, 000000, 000000\n";

    /// An SPU from ffmpeg's `dvdsub` encoder: 4x2 at (8, 8), lines
    /// 1,1,2,2 and 2,2,1,1; colour 1 is palette entry 7, colour 2 entry
    /// 0, both opaque; shown at once, hidden at tick 0xFFFF (the
    /// encoder's "no end" for a PGS source). Its control sequences start
    /// at byte 6, the colour map command at 10 and the alpha one at 13.
    const SPU: [u8; 36] = [
        0x00, 0x24, 0x00, 0x06, 0x9A, 0xA9, 0x00, 0x00, 0x00, 0x1E, 0x03, 0x00, 0x70, 0x04, 0x0F,
        0xF0, 0x05, 0x00, 0x80, 0x0B, 0x00, 0x80, 0x09, 0x06, 0x00, 0x04, 0x00, 0x05, 0x01, 0xFF,
        0xFF, 0xFF, 0x00, 0x1E, 0x02, 0xFF,
    ];

    const BLACK: [u8; 4] = [0, 0, 0, 255];

    fn decoder() -> VobSubDecoder {
        VobSubDecoder::new(PRIVATE).expect("decoder")
    }

    fn only_bitmap(picture: &SubtitlePicture) -> &SubtitleBitmap {
        let [bitmap] = picture.bitmaps.as_slice() else {
            panic!("one bitmap: {picture:?}");
        };
        bitmap
    }

    #[test]
    fn private_data_gives_the_palette_and_canvas() {
        let decoder = decoder();
        assert_eq!((decoder.canvas_width, decoder.canvas_height), (64, 36));
        let palette = decoder.palette.expect("palette");
        assert_eq!(palette[..4], [0, 0xFF_FFFF, 0x80_8080, 0xFF_0000]);
        assert!(
            VobSubDecoder::new(b"size: 0x36\n").is_none(),
            "invalid size"
        );
        // A later line that is not UTF-8 does not hide the size; the
        // int keeps the low 32 bits of a number too large for it.
        let latin = VobSubDecoder::new(b"size: 4294968016x576\n# caf\xE9\n").expect("decoder");
        assert_eq!((latin.canvas_width, latin.canvas_height), (720, 576));
    }

    #[test]
    fn spus_decode_with_their_times() {
        let picture = decoder().decode(&SPU, Some(0)).expect("picture");
        assert_eq!((picture.start_ms, picture.end_ms), (0, 745_642));
        let bitmap = only_bitmap(&picture);
        assert_eq!(
            (bitmap.x, bitmap.y, bitmap.width, bitmap.height),
            (8, 8, 4, 2)
        );
        assert!(!bitmap.forced);
        assert_eq!(bitmap.rgba, [BLACK; 8].concat());
        // A start date of 16 ticks: 182 ms.
        let mut later = SPU;
        later[7] = 0x10;
        let picture = decoder().decode(&later, Some(0)).expect("picture");
        assert_eq!(picture.start_ms, 182);
    }

    #[test]
    fn colours_are_guessed_without_a_palette() {
        let mut decoder = VobSubDecoder::new(b"size: 64x36\n").expect("decoder");
        let picture = decoder.decode(&SPU, Some(0)).expect("picture");
        // Two opaque colours: black, then white at level 0xFF.
        let white = [254, 254, 254, 255];
        let expected = [BLACK, BLACK, white, white, white, white, BLACK, BLACK].concat();
        assert_eq!(only_bitmap(&picture).rgba, expected);
        // Alpha times 17 keeps its low byte (HD alphas reach 255).
        decoder.alpha[0] = 0x10;
        decoder.colour_map = [1, 2, 3, 4];
        assert_eq!(decoder.guess_palette()[0][3], 0x10);
    }

    #[test]
    fn colour_maps_and_alphas_carry_over() {
        // The SPU without its colour map and alpha commands (start
        // commands in their place).
        let mut bare = SPU;
        bare[10..16].fill(0x01);
        assert_eq!(decoder().decode(&bare, Some(0)), None, "all transparent");
        let mut decoder = decoder();
        let first = decoder.decode(&SPU, Some(0)).expect("picture");
        assert_eq!(decoder.decode(&bare, Some(0)), Some(first));
    }

    /// `SPU` with `gap` bytes between its run-length data and its
    /// control sequences, as DVDs lay them out.
    fn spaced(gap: u8) -> Vec<u8> {
        let shift = |value: u16| (value + u16::from(gap)).to_be_bytes();
        let mut data = Vec::new();
        data.extend_from_slice(&shift(0x24));
        data.extend_from_slice(&shift(0x06));
        data.extend_from_slice(&SPU[4..6]);
        data.extend(std::iter::repeat_n(0, usize::from(gap)));
        let mut control = SPU[6..].to_vec();
        for at in [2, 26] {
            let next = u16::from_be_bytes([control[at], control[at + 1]]);
            control[at..at + 2].copy_from_slice(&shift(next));
        }
        data.extend(control);
        data
    }

    #[test]
    fn split_spus_are_put_back_together() {
        let whole = decoder().decode(&SPU, Some(0)).expect("picture");
        let spu = spaced(40);
        let mut decoder = decoder();
        // The control sequences lie past the first part: kept for later.
        assert_eq!(decoder.decode(&spu[..20], Some(0)), None, "incomplete");
        assert_eq!(decoder.decode(&[], Some(0)), None, "empty packets");
        assert_eq!(decoder.pending.len(), 20, "empty packets add nothing");
        assert_eq!(decoder.decode(&spu[20..], Some(0)), Some(whole));
        assert!(decoder.pending.is_empty(), "the buffer is emptied");
    }

    #[test]
    fn damage_drops_or_keeps_the_buffer_as_ffmpeg_does() {
        let spu = spaced(40);
        // Control sequences with no bitmap: the buffer is dropped.
        let mut failed = decoder();
        assert_eq!(failed.decode(&spu[..20], Some(0)), None);
        assert_eq!(failed.decode(&[0xFF; 40], Some(0)), None);
        assert!(failed.pending.is_empty(), "dropped on failure");
        // Too large to put together: dropped.
        let mut large = decoder();
        assert_eq!(large.decode(&spu[..20], Some(0)), None);
        assert_eq!(large.decode(&vec![0; MAX_SPU], Some(0)), None);
        assert!(large.pending.is_empty(), "dropped when too large");
        // Control past the SPU's own size: discarded, nothing kept.
        let mut discarded = decoder();
        let packet = [0x00, 0x08, 0x00, 0x40, 0, 0, 0, 0, 0, 0];
        assert_eq!(discarded.decode(&packet, Some(0)), None);
        assert!(discarded.pending.is_empty(), "a lone discarded packet");
        assert!(discarded.decode(&SPU, Some(0)).is_some(), "decodes on");
    }

    /// An SPU with `sequences` control sequences, each decoding the same
    /// 4096 by 4096 bitmap (every line one run of colour 2 to its end).
    fn repeating_spu(sequences: u16) -> Vec<u8> {
        let rle_at: u16 = 4;
        let control_at: u16 = rle_at + 4096;
        let sequence_size: u16 = 20;
        let size = control_at + sequences * sequence_size;
        let mut data = Vec::new();
        data.extend_from_slice(&size.to_be_bytes());
        data.extend_from_slice(&control_at.to_be_bytes());
        for _ in 0..2048 {
            data.extend_from_slice(&[0x00, 0x02]);
        }
        for index in 0..sequences {
            let at = control_at + index * sequence_size;
            let next = if index + 1 == sequences {
                at
            } else {
                at + sequence_size
            };
            data.extend_from_slice(&[0, 0]);
            data.extend_from_slice(&next.to_be_bytes());
            // Every colour opaque, then the area.
            data.extend_from_slice(&[0x04, 0xFF, 0xFF]);
            data.extend_from_slice(&[0x05, 0x00, 0x0F, 0xFF, 0x00, 0x0F, 0xFF]);
            data.push(0x06);
            data.extend_from_slice(&rle_at.to_be_bytes());
            data.extend_from_slice(&rle_at.to_be_bytes());
            data.push(0xFF);
        }
        data
    }

    #[test]
    fn bitmaps_decoded_per_packet_are_limited() {
        let picture = decoder()
            .decode(&repeating_spu(1), Some(0))
            .expect("picture");
        assert_eq!(only_bitmap(&picture).width, 4096);
        assert!(
            decoder().decode(&repeating_spu(3), Some(0)).is_none(),
            "a third full bitmap is past the budget"
        );
    }

    /// An HD SPU (4-byte offsets, 8-bit runs): 4x2 at (0, 0), line 0
    /// colour 200 to the end in one long run, line 1 four single pixels
    /// of colour 3. Colour 200 is white and opaque, colour 3 black at
    /// half alpha.
    fn hd_spu() -> Vec<u8> {
        // Line 0: run, wide colour 200, long run of 0 (the rest).
        let first_field = [0xF2, 0x20, 0x00];
        // Line 1: four times: no run, narrow colour 3.
        let second_field = [0x33, 0x33];
        let control_at: u32 = 10 + 3 + 2;
        let mut control = Vec::new();
        control.extend_from_slice(&[0, 0]);
        control.extend_from_slice(&control_at.to_be_bytes());
        control.push(0x83);
        let mut palette = vec![0; 768];
        palette[200 * 3..200 * 3 + 3].copy_from_slice(&[235, 128, 128]);
        palette[3 * 3..3 * 3 + 3].copy_from_slice(&[16, 128, 128]);
        control.extend(palette);
        control.push(0x84);
        let mut contrast = vec![0xFF; 256];
        contrast[200] = 0;
        contrast[3] = 0x7F;
        control.extend(contrast);
        control.extend_from_slice(&[0x85, 0x00, 0x00, 0x03, 0x00, 0x00, 0x01]);
        control.push(0x86);
        control.extend_from_slice(&10_u32.to_be_bytes());
        control.extend_from_slice(&13_u32.to_be_bytes());
        control.extend_from_slice(&[0x01, 0xFF]);
        let size = u32::try_from(10 + 5 + control.len()).expect("small");
        let mut data = vec![0, 0];
        data.extend_from_slice(&size.to_be_bytes());
        data.extend_from_slice(&control_at.to_be_bytes());
        data.extend_from_slice(&first_field);
        data.extend_from_slice(&second_field);
        data.extend(control);
        data
    }

    #[test]
    fn hd_spus_take_8_bit_runs_and_their_own_palette() {
        let picture = decoder().decode(&hd_spu(), Some(0)).expect("picture");
        let bitmap = only_bitmap(&picture);
        assert_eq!(
            (bitmap.x, bitmap.y, bitmap.width, bitmap.height),
            (0, 0, 4, 2)
        );
        let white = [255, 255, 255, 255];
        let shadow = [0, 0, 0, 128];
        assert_eq!(bitmap.rgba, [[white; 4], [shadow; 4]].concat().concat());
    }

    #[test]
    fn two_bit_runs() {
        let mut used = [false; 256];
        let mut bitmap = vec![9; 8];
        // A run of 3 of colour 1 (0x0D: 3 << 2 | 1), the rest of the line
        // in colour 2 (0x0002 as four nibbles), byte aligned.
        let data = [0xD0, 0x00, 0x20];
        assert!(decode_field(&mut bitmap, 8, 1, &mut used, &data, false));
        assert_eq!(bitmap, [1, 1, 1, 2, 2, 2, 2, 2]);
        assert!(used[1] && used[2]);
    }

    #[test]
    fn palettes_parse_as_strtoul_does() {
        let palette = parse_palette(b"0x10, ff,\x0Bzz 20");
        assert_eq!(palette[..3], [0x10, 0xFF, 0]);
        assert_eq!(strtoul_hex(b"\x0B -1"), (0xFFFF_FFFF, 4));
        assert_eq!(parse_size(b"\x0B720x576"), Some((720, 576)));
    }
}
