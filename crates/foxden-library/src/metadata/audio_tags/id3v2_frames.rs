//! `read_id3v2`: ID3v2 frames into a [`TagData`] the way ATL's `ID3v2`
//! reader decodes them (`readFrame`).

use foxden_probe::Id3v2Frame;

use crate::metadata::audio_tags::atl_field;
use crate::metadata::audio_tags::atl_genres::GENRES;
use crate::metadata::audio_tags::tag_data::LyricsSource;
use crate::metadata::audio_tags::tag_data::SEPARATOR;
use crate::metadata::audio_tags::tag_data::SyncedLine;
use crate::metadata::audio_tags::tag_data::TagData;

/// Frames without an encoding byte.
const NO_ENCODING: [&str; 9] = [
    "POPM", "WCOM", "WCOP", "WOAF", "WOAR", "WOAS", "WORS", "WPAY", "WPUB",
];
/// The byte-order mark as a decoded character.
const BOM: char = '\u{feff}';

/// A text encoding of an ID3v2 frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Encoding {
    Latin1,
    Utf16Le,
    Utf16Be,
    Utf8,
}

/// The tag block the frames make.
#[must_use]
pub fn read_id3v2(frames: &[Id3v2Frame]) -> TagData {
    let mut tag = TagData::default();
    for frame in frames {
        read_frame(frame, &mut tag);
    }
    tag
}

fn read_frame(frame: &Id3v2Frame, tag: &mut TagData) {
    let id = frame.id.as_str();
    let skipped = [
        "APIC", "PIC", "COM", "POP", "CTO", "CHA", "GEO", "PRIV", "WXX", "IPL", "TIPL",
    ];
    if skipped.iter().any(|prefix| id.starts_with(prefix)) {
        return;
    }
    let (mut encoding, mut data) = match frame.data.split_first() {
        Some((&code, rest)) if !NO_ENCODING.contains(&id) && code <= 3 => (encoding_of(code), rest),
        // A missing or invalid encoding byte is Latin-1 data.
        _ => (Encoding::Latin1, frame.data.as_slice()),
    };
    let lyrics = id.starts_with("USL") || id.starts_with("ULT") || id.starts_with("SYL");
    if lyrics {
        // Language (3 bytes); SYLT adds timestamp format and content type.
        let header = if id.starts_with("SYL") { 5 } else { 3 };
        let Some(rest) = data.get(header..) else {
            return;
        };
        let (_, used) = null_terminated(rest, encoding);
        data = &rest[used..];
    }
    if encoding == Encoding::Utf16Le
        && let Some((found, used)) = bom(data)
    {
        encoding = found;
        data = &data[used..];
    }
    if id.starts_with("SYL") {
        tag.lyrics
            .push(LyricsSource::Synchronized(synced_lines(data, encoding)));
        return;
    }
    let text = strip_ending_zeros(decode(data, encoding));
    if lyrics {
        if !text.is_empty() {
            tag.lyrics.push(LyricsSource::Text(text));
        }
        return;
    }
    if id.starts_with("TXX") {
        let mut parts = text.split('\0');
        let key = parts.next().unwrap_or_default().to_owned();
        let mut value = parts.collect::<Vec<&str>>().join(&SEPARATOR.to_string());
        if encoding != Encoding::Latin1 {
            value = value.replace(BOM, "");
        }
        tag.set(&key, atl_field::id3v2(&key, frame.version), value);
        return;
    }
    let value = text_value(id, frame.version, text);
    tag.set(id, atl_field::id3v2(id, frame.version), value);
}

/// A frame's text as ATL stores it: genre numbers named; ID3v2.4 text
/// frames' NUL-separated values joined with the separator (byte-order
/// marks in front of later values dropped; ATL keeps them, ADR 0012).
fn text_value(id: &str, version: u8, text: String) -> String {
    if is_genre(id) {
        return genres(&text);
    }
    if !id.starts_with('T') || version != 4 {
        return text;
    }
    let parts: Vec<String> = text
        .trim()
        .split('\0')
        .map(|part| part.replace(BOM, ""))
        .filter(|part| !part.is_empty())
        .collect();
    parts.join(&SEPARATOR.to_string())
}

fn encoding_of(code: u8) -> Encoding {
    match code {
        1 => Encoding::Utf16Le,
        2 => Encoding::Utf16Be,
        3 => Encoding::Utf8,
        _ => Encoding::Latin1,
    }
}

/// `readBOM`: up to three of 0x00/0xFE/0xFF until both 0xFE and 0xFF were
/// seen; big-endian when 0xFE comes first. `None` (and nothing consumed)
/// without one.
fn bom(data: &[u8]) -> Option<(Encoding, usize)> {
    let mut encoding = Encoding::Utf16Le;
    let (mut seen_fe, mut seen_ff, mut first) = (false, false, true);
    for (index, byte) in data.iter().enumerate().take(4) {
        if !matches!(byte, 0 | 0xFE | 0xFF) || index > 2 {
            return None;
        }
        seen_fe |= *byte == 0xFE;
        seen_ff |= *byte == 0xFF;
        if first && *byte > 0 {
            if *byte == 0xFE {
                encoding = Encoding::Utf16Be;
            }
            first = false;
        }
        if seen_fe && seen_ff {
            return Some((encoding, index + 1));
        }
    }
    None
}

fn decode(data: &[u8], encoding: Encoding) -> String {
    match encoding {
        Encoding::Latin1 => data.iter().map(|byte| char::from(*byte)).collect(),
        Encoding::Utf8 => String::from_utf8_lossy(data).into_owned(),
        Encoding::Utf16Le | Encoding::Utf16Be => {
            let mut units = Vec::with_capacity(data.len() / 2);
            for pair in data.chunks(2) {
                let unit = match (pair, encoding) {
                    ([low, high], Encoding::Utf16Le) => u16::from_le_bytes([*low, *high]),
                    ([high, low], _) => u16::from_be_bytes([*high, *low]),
                    _ => 0xFFFD,
                };
                units.push(unit);
            }
            String::from_utf16_lossy(&units)
        }
    }
}

/// A NUL-terminated string (two NUL bytes in UTF-16) and the bytes used.
fn null_terminated(data: &[u8], encoding: Encoding) -> (String, usize) {
    let width = if matches!(encoding, Encoding::Utf16Le | Encoding::Utf16Be) {
        2
    } else {
        1
    };
    let mut end = 0;
    while end + width <= data.len() {
        if data[end..end + width].iter().all(|byte| *byte == 0) {
            return (decode(&data[..end], encoding), end + width);
        }
        end += width;
    }
    (decode(data, encoding), data.len())
}

/// `SYLT` phrases: text then a 4-byte timestamp, an optional newline in
/// front.
fn synced_lines(mut data: &[u8], encoding: Encoding) -> Vec<SyncedLine> {
    let mut lines = Vec::new();
    while !data.is_empty() {
        if data[0] == b'\n' {
            data = &data[1..];
        }
        let (text, used) = null_terminated(data, encoding);
        let Some(stamp) = data.get(used..used + 4) else {
            break;
        };
        lines.push(SyncedLine {
            milliseconds: u32::from_be_bytes([stamp[0], stamp[1], stamp[2], stamp[3]]),
            text,
        });
        data = &data[used + 4..];
    }
    lines
}

fn strip_ending_zeros(text: String) -> String {
    let trimmed = text.trim_end_matches('\0');
    if trimmed.len() == text.len() {
        text
    } else {
        trimmed.to_owned()
    }
}

fn is_genre(id: &str) -> bool {
    matches!(id, "TCO" | "TCON")
}

/// `extractGenreFromID3v2Code`: "(17)", "17", "Rock" or several, each
/// index an ATL genre name, distinct in order.
fn genres(text: &str) -> String {
    let mut found: Vec<String> = Vec::new();
    for part in text.trim().replace(BOM, "").split(['\0', '(', ')']) {
        if part.is_empty() {
            continue;
        }
        let name = part
            .parse::<usize>()
            .ok()
            .filter(|_| part.bytes().all(|byte| byte.is_ascii_digit()))
            .and_then(|index| GENRES.get(index))
            .map_or_else(|| part.to_owned(), |name| (*name).to_owned());
        if !found.contains(&name) {
            found.push(name);
        }
    }
    found.join(&SEPARATOR.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metadata::audio_tags::atl_field::AtlField;

    fn frame(version: u8, id: &str, data: &[u8]) -> Id3v2Frame {
        Id3v2Frame {
            version,
            id: id.to_owned(),
            data: data.to_vec(),
        }
    }

    #[test]
    fn text_frames_and_txxx() {
        let tag = read_id3v2(&[
            frame(4, "TPE1", b"\x03A\0B\0"),
            frame(3, "TPE2", b"\x00X/Y\0"),
            frame(3, "TCOM", b"\x00C\0D"),
            frame(3, "TCON", b"\x00(17)Rock"),
            frame(4, "TXXX", b"\x03MusicBrainz Album Id\0abc\0"),
            frame(3, "UFID", b"http://musicbrainz.org\0id-1"),
            frame(3, "TIT2", b"\x01\xff\xfeH\0i\0\0\0"),
        ]);
        assert_eq!(tag.get(AtlField::Artist), Some("A\u{1f}B"), "v2.4 values");
        assert_eq!(
            tag.get(AtlField::AlbumArtist),
            Some("X/Y"),
            "v2.3 kept whole"
        );
        assert_eq!(
            tag.get(AtlField::Composer),
            Some("C\0D"),
            "v2.3 NULs are not separators"
        );
        assert_eq!(tag.get(AtlField::Genre), Some("Rock"), "17 is Rock, once");
        assert_eq!(tag.get(AtlField::Title), Some("Hi"), "UTF-16 with BOM");
        let keys: Vec<(&str, &str)> = tag
            .additional
            .iter()
            .map(|field| (field.key.as_str(), field.value.as_str()))
            .collect();
        assert_eq!(
            keys,
            [
                ("MusicBrainz Album Id", "abc"),
                ("UFID", "http://musicbrainz.org\0id-1")
            ]
        );
    }

    #[test]
    fn lyrics_frames() {
        let tag = read_id3v2(&[
            frame(3, "USLT", b"\x00engdesc\0Some words"),
            frame(3, "SYLT", b"\x00eng\x02\x01\0Line\0\0\0\x03\xe8"),
        ]);
        assert_eq!(tag.lyrics[0], LyricsSource::Text("Some words".to_owned()));
        assert_eq!(
            tag.lyrics[1],
            LyricsSource::Synchronized(vec![SyncedLine {
                milliseconds: 1000,
                text: "Line".to_owned()
            }])
        );
    }
}
