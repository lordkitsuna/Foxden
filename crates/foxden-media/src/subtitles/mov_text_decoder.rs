//! `MovTextDecoder`: ffmpeg's `mov_text` (3GPP timed text, MP4 `tx3g`)
//! decoder (libavcodec `movtextdec.c`): the sample description's default
//! style for the subtitle header, and each sample's text with its style,
//! highlight and wrap boxes as ASS override codes.

use std::fmt::Write;

use crate::subtitles::srt_encoder::HeaderStyle;

const STYLE_FLAG_BOLD: u8 = 1;
const STYLE_FLAG_ITALIC: u8 = 2;
const STYLE_FLAG_UNDERLINE: u8 = 4;
/// The fixed part of a `tx3g` description.
const BOX_SIZE_INITIAL: usize = 40;

/// A style record (`StyleBox`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct StyleRecord {
    start: u16,
    end: u16,
    bold: u8,
    italic: u8,
    underline: u8,
    /// BGR.
    color: i32,
    alpha: u8,
    font_size: u8,
    font_id: u16,
}

impl StyleRecord {
    /// `mov_text_parse_style_record`: font id, flags, size, RGBA.
    fn parse(bytes: &[u8]) -> Self {
        let byte = |index: usize| bytes.get(index).copied().unwrap_or(0);
        let flags = byte(2);
        let rgb = i32::from(byte(4)) << 16 | i32::from(byte(5)) << 8 | i32::from(byte(6));
        Self {
            start: 0,
            end: 0,
            font_id: u16::from_be_bytes([byte(0), byte(1)]),
            bold: u8::from(flags & STYLE_FLAG_BOLD != 0),
            italic: u8::from(flags & STYLE_FLAG_ITALIC != 0),
            underline: u8::from(flags & STYLE_FLAG_UNDERLINE != 0),
            font_size: byte(3),
            color: rgb_to_bgr(rgb),
            alpha: byte(7),
        }
    }

    /// `styles_equivalent`.
    fn same_look(&self, other: &Self) -> bool {
        self.bold == other.bold
            && self.italic == other.italic
            && self.underline == other.underline
            && self.color == other.color
            && self.alpha == other.alpha
            && self.font_size == other.font_size
            && self.font_id == other.font_id
    }
}

fn rgb_to_bgr(color: i32) -> i32 {
    (color & 0xFF) << 16 | (color & 0xFF00) | ((color >> 16) & 0xFF)
}

/// A sample ffmpeg's decoder rejects (`AVERROR_INVALIDDATA`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("invalid mov_text sample")]
pub struct InvalidSample;

/// A font table entry.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Font {
    id: u16,
    name: String,
}

/// The boxes of one sample.
#[derive(Debug, Clone, Default)]
struct SampleBoxes {
    styles: Option<Vec<StyleRecord>>,
    highlight: Option<(u16, u16)>,
    highlight_color: Option<[u8; 4]>,
    wrap: Option<u8>,
}

/// The decoder of one track.
#[derive(Debug, Clone, Default)]
pub struct MovTextDecoder {
    default_style: StyleRecord,
    font: String,
    fonts: Vec<Font>,
    back_color: i32,
    back_alpha: u8,
    alignment: i32,
    /// `mov_text_tx3g` succeeded: the header carries the default style.
    styled_header: bool,
}

impl MovTextDecoder {
    /// `mov_text_init` with the track's extradata (the `tx3g` entry after
    /// its 16-byte head).
    #[must_use]
    pub fn new(extradata: &[u8]) -> Self {
        let mut decoder = Self::default();
        decoder.styled_header = decoder.read_description(extradata);
        decoder
    }

    /// `mov_text_tx3g`; whether it read the whole description.
    fn read_description(&mut self, data: &[u8]) -> bool {
        let Some(mut remaining) = data.len().checked_sub(BOX_SIZE_INITIAL) else {
            return false;
        };
        #[expect(clippy::cast_possible_wrap, reason = "int8_t alignment values")]
        let (horizontal, vertical) = (data[4] as i8, data[5] as i8);
        self.alignment = match (horizontal, vertical) {
            (0, 0) => 7,
            (0, 1) => 4,
            (0, -1) => 1,
            (1, 0) => 8,
            (1, 1) => 5,
            (1, -1) => 2,
            (-1, 0) => 9,
            (-1, 1) => 6,
            (-1, -1) => 3,
            _ => 0,
        };
        let back = i32::from(data[6]) << 16 | i32::from(data[7]) << 8 | i32::from(data[8]);
        self.back_color = rgb_to_bgr(back);
        self.back_alpha = data[9];
        self.default_style = StyleRecord::parse(&data[22..30]);
        self.font = "Arial".to_owned();
        let entries = usize::from(u16::from_be_bytes([data[38], data[39]]));
        if entries == 0 {
            return true;
        }
        let Some(left) = remaining.checked_sub(3 * entries) else {
            return false;
        };
        remaining = left;
        let mut at = BOX_SIZE_INITIAL;
        let mut chosen = None;
        for _ in 0..entries {
            let id = u16::from_be_bytes([data[at], data[at + 1]]);
            let length = usize::from(data[at + 2]);
            at += 3;
            let Some(left) = remaining.checked_sub(length) else {
                self.fonts.clear();
                return false;
            };
            remaining = left;
            let name = String::from_utf8_lossy(&data[at..at + length]);
            let name = name.split('\0').next().unwrap_or_default().to_owned();
            at += length;
            if id == self.default_style.font_id {
                chosen = Some(self.fonts.len());
            }
            self.fonts.push(Font { id, name });
        }
        if let Some(position) = chosen {
            self.font = self.fonts[position].name.clone();
        }
        true
    }

    /// The default style `ff_ass_subtitle_header_full` gets.
    #[must_use]
    pub fn header_style(&self) -> HeaderStyle {
        if !self.styled_header {
            return HeaderStyle::default_header();
        }
        let style = &self.default_style;
        let primary = (255 - i32::from(style.alpha)) << 24 | style.color;
        HeaderStyle {
            font: self.font.clone(),
            font_size: i32::from(style.font_size),
            primary_color: primary,
            back_color: (255 - i32::from(self.back_alpha)) << 24 | self.back_color,
            bold: i32::from(style.bold),
            italic: i32::from(style.italic),
            underline: i32::from(style.underline),
            alignment: self.alignment,
        }
    }

    /// `mov_text_decode_frame`: `Ok(None)` for the two-byte end markers,
    /// `Err` for a bad packet.
    ///
    /// # Errors
    /// A packet under two bytes, a non-zero two-byte packet, or a box size
    /// below its header.
    pub fn decode(&self, packet: &[u8]) -> Result<Option<Vec<u8>>, InvalidSample> {
        if packet.len() < 2 {
            return Err(InvalidSample);
        }
        let text_length = usize::from(u16::from_be_bytes([packet[0], packet[1]]));
        if packet.len() == 2 {
            return if text_length == 0 {
                Ok(None)
            } else {
                Err(InvalidSample)
            };
        }
        let end = (2 + text_length).min(packet.len());
        let text = &packet[2..end];
        let boxes = if text_length + 2 < packet.len() {
            self.read_boxes(&packet[end..])?
        } else {
            SampleBoxes::default()
        };
        Ok(Some(self.text_to_ass(text, &boxes)))
    }

    /// The boxes after the text (`styl`, `hlit`, `hclr`, `twrp`).
    fn read_boxes(&self, mut data: &[u8]) -> Result<SampleBoxes, InvalidSample> {
        let mut boxes = SampleBoxes::default();
        while data.len() >= 8 {
            let mut size = u64::from(u32::from_be_bytes([data[0], data[1], data[2], data[3]]));
            let kind = [data[4], data[5], data[6], data[7]];
            let mut header = 8;
            if size == 1 {
                if data.len() < 16 {
                    break;
                }
                let mut wide = [0; 8];
                wide.copy_from_slice(&data[8..16]);
                size = u64::from_be_bytes(wide);
                header = 16;
            }
            let payload_size = size.checked_sub(header as u64).ok_or(InvalidSample)?;
            let rest = &data[header..];
            let Some(payload_len) = usize::try_from(payload_size)
                .ok()
                .filter(|len| *len <= rest.len())
            else {
                break;
            };
            let payload = &rest[..payload_len];
            match &kind {
                b"styl" if payload_len >= 2 => boxes.styles = self.read_styles(payload),
                b"hlit" if payload_len >= 4 => {
                    boxes.highlight = Some((
                        u16::from_be_bytes([payload[0], payload[1]]),
                        u16::from_be_bytes([payload[2], payload[3]]),
                    ));
                }
                b"hclr" if payload_len >= 4 => {
                    boxes.highlight_color = Some([payload[0], payload[1], payload[2], payload[3]]);
                }
                b"twrp" if payload_len >= 1 => boxes.wrap = Some(payload[0]),
                _ => {}
            }
            data = &rest[payload_len..];
        }
        Ok(boxes)
    }

    /// `decode_styl`: records in order, empty ones and ones equal to the
    /// default dropped, equal neighbours merged; `Some(empty)` when the box
    /// is invalid (the box still counts as present).
    fn read_styles(&self, payload: &[u8]) -> Option<Vec<StyleRecord>> {
        let count = usize::from(u16::from_be_bytes([payload[0], payload[1]]));
        if 2 + count * 12 > payload.len() {
            return None;
        }
        let mut styles: Vec<StyleRecord> = Vec::with_capacity(count);
        for record in payload[2..2 + count * 12].as_chunks::<12>().0 {
            let start = u16::from_be_bytes([record[0], record[1]]);
            let end = u16::from_be_bytes([record[2], record[3]]);
            if end < start || styles.last().is_some_and(|previous| start < previous.end) {
                return Some(Vec::new());
            }
            if start == end {
                continue;
            }
            let mut style = StyleRecord::parse(&record[4..]);
            style.start = start;
            style.end = end;
            if style.same_look(&self.default_style) {
                continue;
            }
            if let Some(previous) = styles.last_mut()
                && style.start == previous.end
                && style.same_look(previous)
            {
                previous.end = style.end;
                continue;
            }
            styles.push(style);
        }
        Some(styles)
    }

    /// `text_to_ass`.
    fn text_to_ass(&self, text: &[u8], boxes: &SampleBoxes) -> Vec<u8> {
        let mut out = Vec::with_capacity(text.len() + 16);
        let default = &self.default_style;
        let mut color = default.color;
        if !text.is_empty()
            && let Some(wrap) = boxes.wrap
        {
            out.extend_from_slice(if wrap == 1 { b"{\\q1}" } else { b"{\\q2}" });
        }
        let styles = boxes.styles.as_deref().unwrap_or_default();
        let mut entry = 0;
        let mut at = 0;
        let mut position: u32 = 0;
        while at < text.len() {
            if boxes.styles.is_some() && entry < styles.len() {
                if position == u32::from(styles[entry].end) {
                    out.extend_from_slice(b"{\\r}");
                    color = default.color;
                    entry += 1;
                }
                if let Some(style) = styles
                    .get(entry)
                    .filter(|style| position == u32::from(style.start))
                {
                    color = self.style_codes(&mut out, style, color);
                }
            }
            if let Some((start, end)) = boxes.highlight {
                let mut codes = String::new();
                if position == u32::from(start) {
                    match boxes.highlight_color {
                        Some(rgba) => {
                            let _ = write!(
                                codes,
                                "{{\\2c&H{:02x}{:02x}{:02x}&}}",
                                rgba[2], rgba[1], rgba[0]
                            );
                        }
                        None => codes.push_str("{\\1c&H000000&}{\\2c&HFFFFFF&}"),
                    }
                }
                if position == u32::from(end) {
                    if boxes.highlight_color.is_some() {
                        let _ = write!(codes, "{{\\2c&H{:X}&}}", default.color);
                    } else {
                        let _ = write!(codes, "{{\\1c&H{color:X}&}}{{\\2c&H{:X}&}}", default.color);
                    }
                }
                out.extend_from_slice(codes.as_bytes());
            }
            let len = utf8_length(&text[at..]).max(1);
            match text[at] {
                b'\r' => {}
                b'\n' => out.extend_from_slice(b"\\N"),
                _ => out.extend_from_slice(&text[at..(at + len).min(text.len())]),
            }
            at += len;
            position += 1;
        }
        out
    }

    /// The override codes where `style` starts; the colour now in force.
    fn style_codes(&self, out: &mut Vec<u8>, style: &StyleRecord, color: i32) -> i32 {
        let default = &self.default_style;
        let mut codes = String::new();
        for (value, base, letter) in [
            (style.bold, default.bold, 'b'),
            (style.italic, default.italic, 'i'),
            (style.underline, default.underline, 'u'),
        ] {
            if value ^ base != 0 {
                let _ = write!(codes, "{{\\{letter}{value}}}");
            }
        }
        if style.font_size != default.font_size {
            let _ = write!(codes, "{{\\fs{}}}", style.font_size);
        }
        if style.font_id != default.font_id {
            for font in self.fonts.iter().filter(|font| font.id == style.font_id) {
                let _ = write!(codes, "{{\\fn{}}}", font.name);
            }
        }
        let mut current = color;
        if default.color != style.color {
            current = style.color;
            let _ = write!(codes, "{{\\1c&H{current:X}&}}");
        }
        if default.alpha != style.alpha {
            let _ = write!(codes, "{{\\1a&H{:02X}&}}", 255 - i32::from(style.alpha));
        }
        out.extend_from_slice(codes.as_bytes());
        current
    }
}

/// `get_utf8_length_at`: the length of the UTF-8 sequence at the start
/// (ffmpeg's `GET_UTF8`, up to six bytes), 0 when invalid.
fn utf8_length(bytes: &[u8]) -> usize {
    let Some(&first) = bytes.first() else {
        return 0;
    };
    if first & 0xC0 == 0x80 || first >= 0xFE {
        return 0;
    }
    let length = first.leading_ones() as usize;
    if length == 0 {
        return 1;
    }
    for index in 1..length {
        match bytes.get(index) {
            Some(byte) if byte & 0xC0 == 0x80 => {}
            _ => return 0,
        }
    }
    length
}

#[cfg(test)]
mod tests {
    use super::MovTextDecoder;

    /// A `tx3g` description: bottom centre, black background, default
    /// style (font 1, size 18, white), one font "Serif".
    fn description() -> Vec<u8> {
        let mut data = vec![0, 0, 0, 0, 1, 0xFF, 0, 0, 0, 0];
        data.extend_from_slice(&[0; 8]);
        data.extend_from_slice(&[0, 0, 0, 0, 0, 1, 0, 18, 0xFF, 0xFF, 0xFF, 0xFF]);
        data.extend_from_slice(&[0, 0, 0, 18]);
        data.extend_from_slice(b"ftab");
        data.extend_from_slice(&[0, 1, 0, 1, 5]);
        data.extend_from_slice(b"Serif");
        data
    }

    #[test]
    fn header_and_styles() {
        let decoder = MovTextDecoder::new(&description());
        let header = decoder.header_style();
        assert_eq!(
            (header.font.as_str(), header.font_size, header.alignment),
            ("Serif", 18, 2)
        );
        let mut packet = vec![0, 5];
        packet.extend_from_slice(b"Hi\nyo");
        packet.extend_from_slice(&[0, 0, 0, 22]);
        packet.extend_from_slice(b"styl");
        packet.extend_from_slice(&[0, 1, 0, 0, 0, 2, 0, 1, 2, 18, 0xFF, 0, 0, 0xFF]);
        let text = decoder.decode(&packet).expect("valid").expect("an event");
        assert_eq!(
            String::from_utf8(text).expect("UTF-8"),
            "{\\i1}{\\1c&HFF&}Hi{\\r}\\Nyo",
            "italic red for two characters"
        );
        assert_eq!(decoder.decode(&[0, 0]), Ok(None));
    }
}
