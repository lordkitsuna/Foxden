//! `Id3v2`: the ID3v2 tags at the start of a file, read as ffmpeg's
//! `id3v2.c` does: text frames into metadata (first value only, first
//! frame wins), comments and lyrics, pictures, chapters and private frames.

use std::io::Read;
use std::io::Seek;

use crate::ProbeError;
use crate::attached_picture::AttachedPicture;
use crate::attached_picture::PICTURE_TYPES;
use crate::byte_cursor;
use crate::codec_names;
use crate::id3v1_genres::GENRES;
use crate::metadata::Metadata;
use crate::picture_size;
use crate::raw_tags::Id3v2Frame;

/// The largest tag read into memory.
const TAG_LIMIT: u64 = 64 * 1024 * 1024;

const FLAG_DATA_LENGTH: u16 = 0x0001;
const FLAG_UNSYNC: u16 = 0x0002;
const FLAG_ENCRYPTION: u16 = 0x0004;
const FLAG_COMPRESSION: u16 = 0x0008;

/// `ff_id3v2_34_metadata_conv`, `id3v2_2_metadata_conv`,
/// `ff_id3v2_4_metadata_conv`, applied in this order.
pub const CONVERSIONS_34: [(&str, &str); 15] = [
    ("TALB", "album"),
    ("TCOM", "composer"),
    ("TCON", "genre"),
    ("TCOP", "copyright"),
    ("TENC", "encoded_by"),
    ("TIT2", "title"),
    ("TLAN", "language"),
    ("TPE1", "artist"),
    ("TPE2", "album_artist"),
    ("TPE3", "performer"),
    ("TPOS", "disc"),
    ("TPUB", "publisher"),
    ("TRCK", "track"),
    ("TSSE", "encoder"),
    ("USLT", "lyrics"),
];
const CONVERSIONS_2: [(&str, &str); 9] = [
    ("TAL", "album"),
    ("TCO", "genre"),
    ("TCP", "compilation"),
    ("TT2", "title"),
    ("TEN", "encoded_by"),
    ("TP1", "artist"),
    ("TP2", "album_artist"),
    ("TP3", "performer"),
    ("TRK", "track"),
];
pub const CONVERSIONS_4: [(&str, &str); 8] = [
    ("TCMP", "compilation"),
    ("TDRC", "date"),
    ("TDRL", "date"),
    ("TDEN", "creation_time"),
    ("TSOA", "album-sort"),
    ("TSOP", "artist-sort"),
    ("TSOT", "title-sort"),
    ("TIT1", "grouping"),
];

/// A `CHAP` frame; times in milliseconds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Id3Chapter {
    pub element_id: String,
    pub start: u32,
    pub end: u32,
    pub tags: Metadata,
}

/// Everything the tags at the start of a file hold.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Id3v2 {
    pub metadata: Metadata,
    pub pictures: Vec<AttachedPicture>,
    pub chapters: Vec<Id3Chapter>,
    /// `PRIV` frames: owner and data.
    pub private: Vec<(String, Vec<u8>)>,
    /// Every readable frame as stored (encrypted and compressed ones
    /// left out), for ATL-style tag reading.
    pub frames: Vec<Id3v2Frame>,
    /// Where the tags end.
    pub end: u64,
}

/// `ff_id3v2_match` + `ff_id3v2_tag_len`: the length of an ID3v2 tag
/// starting `head` (at least 10 bytes), footer included.
#[must_use]
pub fn tag_length(head: &[u8]) -> Option<u64> {
    let matches = head.len() >= 10
        && head.starts_with(b"ID3")
        && head[3] != 0xFF
        && head[4] != 0xFF
        && head[6..10].iter().all(|byte| byte & 0x80 == 0);
    if !matches {
        return None;
    }
    let size = head[6..10]
        .iter()
        .fold(0_u64, |size, byte| (size << 7) | u64::from(*byte));
    Some(size + 10 + if head[5] & 0x10 != 0 { 10 } else { 0 })
}

impl Id3v2 {
    /// Reads consecutive tags from the start of the file (`ff_id3v2_read`),
    /// then applies ffmpeg's key conversions and date merging.
    ///
    /// # Errors
    /// Reading fails, or a frame we need is compressed (left to ffprobe).
    pub fn read<R: Read + Seek>(reader: &mut R, file_size: u64) -> Result<Self, ProbeError> {
        let mut tags = Self::default();
        let mut position = 0;
        loop {
            let head = byte_cursor::read_at(reader, position, 10)?;
            if head.len() < 10 || tag_length(&head).is_none() {
                break;
            }
            let length = head[6..10]
                .iter()
                .fold(0_u64, |size, byte| (size << 7) | u64::from(*byte));
            if length > TAG_LIMIT {
                return Err(ProbeError::Unsupported("ID3v2 tag too large"));
            }
            // A few bytes past the tag let the size heuristic look at the
            // next frame id.
            let data = byte_cursor::read_at(reader, position + 10, length + 16)?;
            let mut end = position + 10 + length;
            tags.parse_tag(
                &data,
                usize::try_from(length).unwrap_or(0),
                head[3],
                head[5],
            )?;
            if head[3] == 4 && head[5] & 0x10 != 0 {
                end += 10;
            }
            position = end.min(file_size);
        }
        tags.end = position;
        tags.metadata.convert(&CONVERSIONS_34);
        tags.metadata.convert(&CONVERSIONS_2);
        tags.metadata.convert(&CONVERSIONS_4);
        merge_date(&mut tags.metadata);
        Ok(tags)
    }

    /// One tag's frames (`id3v2_parse`).
    fn parse_tag(
        &mut self,
        data: &[u8],
        mut length: usize,
        version: u8,
        flags: u8,
    ) -> Result<(), ProbeError> {
        let (is_v34, header_length) = match version {
            2 if flags & 0x40 == 0 => (false, 6),
            3 | 4 => (true, 10),
            _ => return Ok(()),
        };
        let unsync = flags & 0x80 != 0;
        let mut position = 0_usize;
        if is_v34 && flags & 0x40 != 0 {
            let Some(skip) = extended_header(data, version, length) else {
                return Ok(());
            };
            position = skip;
            length -= skip;
        }
        while length >= header_length {
            let Some((id, size, frame_flags)) = frame_header(data, position, version, length)
            else {
                break;
            };
            if size > 1 << 28 {
                break;
            }
            let size_usize = usize::try_from(size).unwrap_or(usize::MAX);
            let Some(left) = length.checked_sub(header_length + size_usize) else {
                break;
            };
            length = left;
            position += header_length;
            let next = position + size_usize;
            if size == 0 {
                continue;
            }
            let Some(raw) = frame_body(data, position, size, frame_flags) else {
                break;
            };
            self.keep_frame(
                version,
                id,
                raw,
                unsync || frame_flags & FLAG_UNSYNC != 0,
                frame_flags,
            );
            if frame_flags & FLAG_ENCRYPTION != 0 {
                // Skipped, as ffmpeg does.
            } else if is_handled(id, is_v34) {
                if frame_flags & FLAG_COMPRESSION != 0 {
                    return Err(ProbeError::Unsupported("compressed ID3v2 frame"));
                }
                let frame = if unsync || frame_flags & FLAG_UNSYNC != 0 {
                    remove_unsync(raw)
                } else {
                    raw.to_vec()
                };
                self.frame(id, &frame, is_v34);
            } else if id[0] == 0 {
                break;
            }
            position = next;
        }
        Ok(())
    }

    /// Keeps a readable frame (not encrypted or compressed) as stored.
    fn keep_frame(&mut self, version: u8, id: &[u8], raw: &[u8], unsync: bool, flags: u16) {
        if flags & (FLAG_ENCRYPTION | FLAG_COMPRESSION) != 0 || id[0] == 0 {
            return;
        }
        self.frames.push(Id3v2Frame {
            version,
            id: String::from_utf8_lossy(id).into_owned(),
            data: if unsync {
                remove_unsync(raw)
            } else {
                raw.to_vec()
            },
        });
    }

    fn frame(&mut self, id: &[u8], frame: &[u8], is_v34: bool) {
        let key = String::from_utf8_lossy(id).into_owned();
        match id {
            [b'T', ..] => read_text(frame, &key, &mut self.metadata),
            b"USLT" => read_lyrics(frame, &mut self.metadata),
            b"COMM" | b"COM" => read_comment(frame, &mut self.metadata),
            b"APIC" | b"PIC" => {
                if let Some(picture) = read_picture(frame, is_v34) {
                    self.pictures.push(picture);
                }
            }
            b"CHAP" => {
                if let Some(chapter) = read_chapter(frame) {
                    self.chapters.push(chapter);
                }
            }
            b"PRIV" => {
                let (owner, used) = decode_text(0, frame).unwrap_or_default();
                self.private.push((owner, frame[used..].to_vec()));
            }
            _ => {}
        }
    }

    /// `ff_id3v2_parse_priv_dict`: `id3v2_priv.<owner>` keys with the data
    /// escaped (`\xNN` outside printable ASCII and for backslashes).
    pub fn private_tags(&self, metadata: &mut Metadata) {
        for (owner, data) in &self.private {
            let key = format!("id3v2_priv.{owner}");
            if metadata.get(&key).is_some() {
                continue;
            }
            let mut escaped = String::new();
            for byte in data {
                if *byte < 32 || *byte > 126 || *byte == b'\\' {
                    escaped.push_str(&format!("\\x{byte:02x}"));
                } else {
                    escaped.push(char::from(*byte));
                }
            }
            metadata.set(&key, Some(&escaped));
        }
    }
}

/// The bytes an extended header takes, length field included; `None`
/// when it claims more than the tag.
fn extended_header(data: &[u8], version: u8, length: usize) -> Option<usize> {
    let mut extended = data
        .get(..4)?
        .iter()
        .fold(0_usize, |size, byte| (size << 7) + usize::from(byte & 0x7F));
    if version == 4 {
        extended = extended.checked_sub(4)?;
    }
    (extended <= length.saturating_sub(4)).then_some(extended + 4)
}

/// A frame's id, size and flags at `position` (`None` stops the tag).
fn frame_header(
    data: &[u8],
    position: usize,
    version: u8,
    length: usize,
) -> Option<(&[u8], u32, u16)> {
    let is_v34 = version != 2;
    let header = data.get(position..position + if is_v34 { 10 } else { 6 })?;
    if !is_v34 {
        return Some((
            &header[..3],
            u32::from_be_bytes([0, header[3], header[4], header[5]]),
            0,
        ));
    }
    let raw = u32::from_be_bytes([header[4], header[5], header[6], header[7]]);
    let size = if version == 4 {
        v24_size(data, position + 8, raw, length)?
    } else {
        raw
    };
    Some((
        &header[..4],
        size,
        u16::from_be_bytes([header[8], header[9]]),
    ))
}

/// A frame's bytes, after the data-length field when there is one;
/// `None` stops the tag.
fn frame_body(data: &[u8], position: usize, size: u32, flags: u16) -> Option<&[u8]> {
    let (start, size) = if flags & FLAG_DATA_LENGTH != 0 {
        (position + 4, size.checked_sub(4)?)
    } else {
        (position, size)
    };
    data.get(start..start + usize::try_from(size).ok()?)
}

/// Frames ffmpeg reads; the rest are skipped.
fn is_handled(id: &[u8], is_v34: bool) -> bool {
    id.first() == Some(&b'T')
        || id == b"USLT"
        || id
            == if is_v34 {
                b"COMM".as_slice()
            } else {
                b"COM".as_slice()
            }
        || if is_v34 {
            matches!(id, b"APIC" | b"CHAP" | b"PRIV" | b"GEOB")
        } else {
            matches!(id, b"PIC" | b"GEO")
        }
}

/// ID3v2.4 sizes should be syncsafe, but some writers use plain ones: when
/// the value is large, check which reading lands on a frame id
/// (`check_tag`). `None` stops reading the tag.
fn v24_size(data: &[u8], after_size: usize, raw: u32, length: usize) -> Option<u32> {
    if raw <= 0x7F {
        return Some(raw);
    }
    let syncsafe = (raw & 0x7F)
        | ((raw & 0x7F00) >> 1)
        | ((raw & 0x7F_0000) >> 2)
        | ((raw & 0x7F00_0000) >> 3);
    if usize::try_from(raw).ok()? >= length {
        return Some(syncsafe);
    }
    let looks_like_id = |size: u32| {
        let at = after_size + 2 + usize::try_from(size).ok()?;
        let id = data.get(at..at + 4)?;
        Some(
            id == [0, 0, 0, 0]
                || id
                    .iter()
                    .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit()),
        )
    };
    if looks_like_id(syncsafe) == Some(true) {
        Some(syncsafe)
    } else if looks_like_id(raw) == Some(true) {
        Some(raw)
    } else {
        None
    }
}

/// Unsynchronisation: a 0x00 after 0xFF is dropped.
fn remove_unsync(data: &[u8]) -> Vec<u8> {
    let mut output = Vec::with_capacity(data.len());
    let mut index = 0;
    while index < data.len() {
        output.push(data[index]);
        index += 1;
        if index < data.len() && data[index - 1] == 0xFF && data[index] == 0 {
            index += 1;
        }
    }
    output
}

/// `decode_str`: one string in an ID3v2 text encoding, up to its
/// terminator or the end of `data`; returns the text and the bytes used.
/// `None` for a missing or wrong byte-order mark.
fn decode_text(encoding: u8, data: &[u8]) -> Option<(String, usize)> {
    match encoding {
        0 => {
            let end = data.iter().position(|byte| *byte == 0);
            let text: String = data[..end.unwrap_or(data.len())]
                .iter()
                .map(|byte| char::from(*byte))
                .collect();
            Some((text, end.map_or(data.len(), |end| end + 1)))
        }
        1 => {
            let big_endian = match data.get(..2)? {
                [0xFF, 0xFE] => false,
                [0xFE, 0xFF] => true,
                _ => return None,
            };
            let (text, used) = decode_utf16(&data[2..], big_endian);
            Some((text, used + 2))
        }
        2 => Some(decode_utf16(data, true)),
        3 => {
            let end = data.iter().position(|byte| *byte == 0);
            let text = String::from_utf8_lossy(&data[..end.unwrap_or(data.len())]).into_owned();
            Some((text, end.map_or(data.len(), |end| end + 1)))
        }
        _ => Some((String::new(), 0)),
    }
}

/// UTF-16 up to a NUL unit; a broken surrogate pair ends the text.
fn decode_utf16(data: &[u8], big_endian: bool) -> (String, usize) {
    let unit = |at: usize| {
        data.get(at..at + 2).map_or(0, |bytes| {
            if big_endian {
                u16::from_be_bytes([bytes[0], bytes[1]])
            } else {
                u16::from_le_bytes([bytes[0], bytes[1]])
            }
        })
    };
    let mut text = String::new();
    let mut used = 0;
    while data.len() - used.min(data.len()) > 1 {
        let first = u32::from(unit(used));
        used += 2;
        if first == 0 {
            break;
        }
        let high = first.wrapping_sub(0xD800);
        let value = if high < 0x800 {
            let low = u32::from(unit(used)).wrapping_sub(0xDC00);
            used += 2;
            if low > 0x3FF || high > 0x3FF {
                break;
            }
            low + (high << 10) + 0x1_0000
        } else {
            first
        };
        text.push(char::from_u32(value).unwrap_or(char::REPLACEMENT_CHARACTER));
    }
    (text, used.min(data.len()))
}

/// A text frame: the first value; `TXXX` uses its description as the key;
/// numeric genres become names. An existing key is kept.
fn read_text(frame: &[u8], key: &str, metadata: &mut Metadata) {
    let Some((&encoding, rest)) = frame.split_first() else {
        return;
    };
    let Some((text, used)) = decode_text(encoding, rest) else {
        return;
    };
    let (key, value) = if key == "TXXX" || key == "TXX" {
        let Some((value, _)) = decode_text(encoding, &rest[used..]) else {
            return;
        };
        (text, value)
    } else if (key == "TCON" || key == "TCO")
        && let Some(genre) = numeric_genre(&text)
    {
        (key.to_owned(), genre.to_owned())
    } else if text.is_empty() {
        return;
    } else {
        (key.to_owned(), text)
    };
    if metadata.get(&key).is_none() {
        metadata.set(&key, Some(&value));
    }
}

/// `sscanf(text, "(%d)")` or `sscanf(text, "%d")` within the genre table.
fn numeric_genre(text: &str) -> Option<&'static str> {
    let number = |text: &str| {
        let text = text.trim_start();
        let (sign, digits) = match text.strip_prefix('-') {
            Some(rest) => (-1, rest),
            None => (1, text.strip_prefix('+').unwrap_or(text)),
        };
        let count = digits.bytes().take_while(u8::is_ascii_digit).count();
        digits[..count]
            .parse::<i64>()
            .ok()
            .map(|value| value * sign)
    };
    let value = text
        .strip_prefix('(')
        .and_then(number)
        .or_else(|| number(text))?;
    GENRES.get(usize::try_from(value).ok()?).copied()
}

/// `USLT`: `lyrics-<description>-<lang>` (or `lyrics-<lang>`).
fn read_lyrics(frame: &[u8], metadata: &mut Metadata) {
    if frame.len() < 4 {
        return;
    }
    let encoding = frame[0];
    let language = String::from_utf8_lossy(&frame[1..4])
        .trim_end_matches('\0')
        .to_owned();
    let Some((description, used)) = decode_text(encoding, &frame[4..]) else {
        return;
    };
    let Some((text, _)) = decode_text(encoding, &frame[4 + used..]) else {
        return;
    };
    let key = if description.is_empty() {
        format!("lyrics-{language}")
    } else {
        format!("lyrics-{description}-{language}")
    };
    metadata.set(&key, Some(&text));
}

/// `COMM`: keyed by its description, else `comment`; an existing key is
/// kept.
fn read_comment(frame: &[u8], metadata: &mut Metadata) {
    if frame.len() < 4 {
        return;
    }
    let encoding = frame[0];
    let Some((description, used)) = decode_text(encoding, &frame[4..]) else {
        return;
    };
    let Some((text, _)) = decode_text(encoding, &frame[4 + used..]) else {
        return;
    };
    let key = if description.is_empty() {
        "comment".to_owned()
    } else {
        description
    };
    if metadata.get(&key).is_none() {
        metadata.set(&key, Some(&text));
    }
}

/// `APIC`/`PIC`: an attached picture (size unknown until decoded).
fn read_picture(frame: &[u8], is_v34: bool) -> Option<AttachedPicture> {
    if frame.len() <= 4 || (!is_v34 && frame.len() <= 6) {
        return None;
    }
    let encoding = frame[0];
    let mut rest = &frame[1..];
    let mime = if is_v34 {
        let end = rest
            .iter()
            .position(|byte| *byte == 0)
            .map_or(rest.len(), |end| end + 1);
        if end >= rest.len() {
            return None;
        }
        let mime = String::from_utf8_lossy(&rest[..end])
            .trim_end_matches('\0')
            .to_owned();
        rest = &rest[end..];
        mime
    } else {
        let mime = String::from_utf8_lossy(&rest[..3]).into_owned();
        rest = &rest[3..];
        mime
    };
    let mut codec = [
        ("image/gif", codec_names::GIF),
        ("image/jpeg", codec_names::MJPEG),
        ("image/jpg", codec_names::MJPEG),
        ("image/png", codec_names::PNG),
        ("image/tiff", codec_names::TIFF),
        ("image/bmp", codec_names::BMP),
        ("JPG", codec_names::MJPEG),
        ("PNG", codec_names::PNG),
    ]
    .into_iter()
    .find(|(name, _)| name.eq_ignore_ascii_case(&mime))
    .map(|(_, codec)| codec)?;
    let (&kind, rest) = rest.split_first()?;
    let kind = PICTURE_TYPES
        .get(usize::from(kind))
        .copied()
        .unwrap_or(PICTURE_TYPES[0]);
    let (description, used) = decode_text(encoding, rest)?;
    let image = &rest[used.min(rest.len())..];
    if image.is_empty() {
        return None;
    }
    if image.starts_with(&[0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1A, b'\n']) {
        codec = codec_names::PNG;
    }
    let description = description.trim_end_matches(' ').to_owned();
    // ID3 gives no size: only decoding the picture does.
    let (width, height) = picture_size::picture_size(codec, image).unwrap_or((0, 0));
    Some(AttachedPicture {
        codec,
        width,
        height,
        kind,
        description: (!description.is_empty()).then_some(description),
        overflow: 0,
        data: image.to_vec(),
    })
}

/// `CHAP`: element id, start and end (ms), and the text sub-frames.
fn read_chapter(frame: &[u8]) -> Option<Id3Chapter> {
    let (element_id, used) = decode_text(0, frame)?;
    let rest = &frame[used..];
    if rest.len() < 16 {
        return None;
    }
    let start = u32::from_be_bytes([rest[0], rest[1], rest[2], rest[3]]);
    let end = u32::from_be_bytes([rest[4], rest[5], rest[6], rest[7]]);
    let mut sub = &rest[16..];
    let mut tags = Metadata::default();
    while sub.len() > 10 {
        let id = String::from_utf8_lossy(&sub[..4]).into_owned();
        let size = usize::try_from(u32::from_be_bytes([sub[4], sub[5], sub[6], sub[7]])).ok()?;
        sub = &sub[10..];
        if size > sub.len() {
            return None;
        }
        if id.starts_with('T') {
            read_text(&sub[..size], &id, &mut tags);
        }
        sub = &sub[size..];
    }
    tags.convert(&CONVERSIONS_34);
    tags.convert(&CONVERSIONS_4);
    Some(Id3Chapter {
        element_id,
        start,
        end,
        tags,
    })
}

/// `merge_date`: ID3v2.3 `TYER` (+ `TDAT`, `TIME`) become `date`.
fn merge_date(metadata: &mut Metadata) {
    let four_digits = |metadata: &Metadata, key: &str| {
        metadata
            .get_exact(key)
            .filter(|value| value.len() == 4 && value.bytes().all(|byte| byte.is_ascii_digit()))
            .map(str::to_owned)
    };
    let Some(year) = four_digits(metadata, "TYER").or_else(|| four_digits(metadata, "TYE")) else {
        return;
    };
    let mut date = year;
    metadata.set("TYER", None);
    metadata.set("TYE", None);
    if let Some(day_month) = four_digits(metadata, "TDAT").or_else(|| four_digits(metadata, "TDA"))
    {
        date.push_str(&format!("-{}-{}", &day_month[2..], &day_month[..2]));
        metadata.set("TDAT", None);
        metadata.set("TDA", None);
        if let Some(time) = four_digits(metadata, "TIME").or_else(|| four_digits(metadata, "TIM")) {
            date.push_str(&format!(" {}:{}", &time[..2], &time[2..]));
            metadata.set("TIME", None);
            metadata.set("TIM", None);
        }
    }
    metadata.set("date", Some(&date));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_encodings_and_genres() {
        assert_eq!(
            decode_text(0, b"caf\xe9\0rest"),
            Some(("café".to_owned(), 5))
        );
        assert_eq!(
            decode_text(1, &[0xFF, 0xFE, b'h', 0, b'i', 0, 0, 0]),
            Some(("hi".to_owned(), 8))
        );
        assert_eq!(decode_text(1, &[0x00, 0x01]), None, "bad BOM");
        assert_eq!(
            decode_text(2, &[0xD8, 0x3D, 0xDE, 0x00]).map(|found| found.0),
            Some("😀".to_owned())
        );
        assert_eq!(numeric_genre("(17)"), Some("Rock"));
        assert_eq!(numeric_genre(" 0"), Some("Blues"));
        assert_eq!(numeric_genre("Rock"), None);
        assert_eq!(
            remove_unsync(&[0xFF, 0x00, 0xE0, 0xFF, 0x00]),
            [0xFF, 0xE0, 0xFF]
        );
    }

    #[test]
    fn dates_merge() {
        let mut metadata = Metadata::default();
        metadata.set("TYER", Some("2026"));
        metadata.set("TDAT", Some("2011"));
        metadata.set("TIME", Some("1234"));
        merge_date(&mut metadata);
        assert_eq!(metadata.get("date"), Some("2026-11-20 12:34"));
        assert_eq!(metadata.get("TYER"), None);
    }
}
