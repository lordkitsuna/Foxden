//! `VorbisComment`: a Vorbis comment block (FLAC, Ogg) into tags,
//! OGM-style chapters and base64 pictures (`ff_vorbis_comment`).

use crate::attached_picture::AttachedPicture;
use crate::chapter_list::ChapterList;
use crate::metadata::Metadata;
use crate::rational::Rational;
use crate::raw_tags::VorbisField;

/// `ff_vorbiscomment_metadata_conv`.
pub const CONVERSIONS: [(&str, &str); 4] = [
    ("ALBUMARTIST", "album_artist"),
    ("TRACKNUMBER", "track"),
    ("DISCNUMBER", "disc"),
    ("DESCRIPTION", "comment"),
];

/// What a comment block adds besides tags.
#[derive(Debug, Default)]
pub struct VorbisComment {
    pub pictures: Vec<AttachedPicture>,
    /// Every `name=value` comment as stored (name as Latin-1, value as
    /// UTF-8), for ATL-style tag reading.
    pub fields: Vec<VorbisField>,
}

impl VorbisComment {
    /// Adds the block's comments to `tags` and `chapters`; pictures are
    /// collected. `None` when the block is malformed (ffmpeg then ignores
    /// it; tags read before the fault are kept).
    pub fn read(data: &[u8], tags: &mut Metadata, chapters: &mut ChapterList) -> Option<Self> {
        let mut found = Self::default();
        let mut rest = data;
        let length = |bytes: &[u8]| {
            bytes
                .get(..4)
                .map(|bytes| u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
        };
        if data.len() < 8 {
            return None;
        }
        let vendor = usize::try_from(length(rest)?).ok()?;
        rest = &rest[4..];
        if rest.len() < vendor + 4 {
            return None;
        }
        rest = &rest[vendor..];
        let mut count = length(rest)?;
        rest = &rest[4..];
        while rest.len() >= 4 && count > 0 {
            let size = usize::try_from(length(rest)?).ok()?;
            rest = &rest[4..];
            if rest.len() < size {
                break;
            }
            found.comment(&rest[..size], tags, chapters);
            rest = &rest[size..];
            count -= 1;
        }
        tags.convert(&CONVERSIONS);
        Some(found)
    }

    /// One `KEY=value` comment.
    fn comment(&mut self, comment: &[u8], tags: &mut Metadata, chapters: &mut ChapterList) {
        let Some(equals) = comment.iter().position(|byte| *byte == b'=') else {
            return;
        };
        let (key, value) = (&comment[..equals], &comment[equals + 1..]);
        self.fields.push(VorbisField {
            name: key.iter().map(|byte| char::from(*byte)).collect(),
            value: String::from_utf8_lossy(value).into_owned(),
        });
        if key.is_empty() || value.is_empty() {
            return;
        }
        let key = c_string(key);
        let value = c_string(value);
        if key.eq_ignore_ascii_case("METADATA_BLOCK_PICTURE") {
            if let Some(picture) = base64_decode(value.as_bytes())
                .and_then(|block| AttachedPicture::parse(&block, false))
            {
                self.pictures.push(picture);
            }
        } else if !ogm_chapter(&key, &value, chapters) {
            if tags.get(&key).is_some() {
                tags.append(&key, ";");
            }
            tags.append(&key, &value);
        }
    }
}

/// Text up to the first NUL, as ffmpeg's C strings read it.
fn c_string(bytes: &[u8]) -> String {
    let end = bytes
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

/// `ogm_chapter`: `CHAPTERnnn=hh:mm:ss.mmm` starts a chapter (in ms),
/// `CHAPTERnnnNAME=` titles it. Returns whether the comment was one.
fn ogm_chapter(key: &str, value: &str, chapters: &mut ChapterList) -> bool {
    let bytes = key.as_bytes();
    if bytes.len() < 9 || !bytes[..7].eq_ignore_ascii_case(b"CHAPTER") {
        return false;
    }
    let Some((number, _)) = leading_number(&key[7..], 3) else {
        return false;
    };
    if bytes.len() <= 10 {
        let Some(millis) = timestamp_millis(value) else {
            return false;
        };
        chapters.add(number, Rational { num: 1, den: 1000 }, millis, None, None);
        true
    } else if bytes[bytes.len() - 4..].eq_ignore_ascii_case(b"NAME") {
        let Some(index) = chapters.find(number) else {
            return false;
        };
        chapters.chapters[index].tags.set("title", Some(value));
        true
    } else {
        false
    }
}

/// `%02d:%02d:%02d.%03d` as `sscanf` reads it: each field up to its width.
fn timestamp_millis(value: &str) -> Option<i64> {
    let (hours, rest) = leading_number(value, 2)?;
    let (minutes, rest) = leading_number(rest.strip_prefix(':')?, 2)?;
    let (seconds, rest) = leading_number(rest.strip_prefix(':')?, 2)?;
    let (millis, _) = leading_number(rest.strip_prefix('.')?, 3)?;
    Some(millis + 1000 * (seconds + 60 * (minutes + 60 * hours)))
}

/// Up to `width` leading digits (at least one) and the rest.
fn leading_number(text: &str, width: usize) -> Option<(i64, &str)> {
    let digits = text
        .bytes()
        .take(width)
        .take_while(u8::is_ascii_digit)
        .count();
    if digits == 0 {
        return None;
    }
    Some((text[..digits].parse().ok()?, &text[digits..]))
}

/// `av_base64_decode`: stops at the first character outside the alphabet.
fn base64_decode(text: &[u8]) -> Option<Vec<u8>> {
    let mut output = Vec::with_capacity(text.len() * 3 / 4);
    let mut buffer = 0_u32;
    let mut bits = 0;
    for byte in text {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => break,
        };
        buffer = (buffer << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            output.push(u8::try_from((buffer >> bits) & 0xFF).ok()?);
        }
    }
    (!output.is_empty()).then_some(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(comments: &[&str]) -> Vec<u8> {
        let mut data = 3_u32.to_le_bytes().to_vec();
        data.extend_from_slice(b"lib");
        data.extend_from_slice(&u32::try_from(comments.len()).expect("few").to_le_bytes());
        for comment in comments {
            data.extend_from_slice(&u32::try_from(comment.len()).expect("short").to_le_bytes());
            data.extend_from_slice(comment.as_bytes());
        }
        data
    }

    #[test]
    fn tags_repeats_chapters_and_conversions() {
        let mut tags = Metadata::default();
        let mut chapters = ChapterList::default();
        let data = block(&[
            "ARTIST=One",
            "artist=Two",
            "TRACKNUMBER=3",
            "EMPTY=",
            "CHAPTER001=00:01:02.5",
            "CHAPTER001NAME=Intro",
            "CHAPTER002NAME=Orphan",
        ]);
        VorbisComment::read(&data, &mut tags, &mut chapters).expect("comments");
        let map = tags.into_map();
        assert_eq!(map.get("artist").map(String::as_str), Some("One;Two"));
        assert_eq!(map.get("track").map(String::as_str), Some("3"));
        assert!(!map.contains_key("EMPTY"));
        assert_eq!(
            map.get("CHAPTER002NAME").map(String::as_str),
            Some("Orphan"),
            "no such chapter: a tag"
        );
        assert_eq!(chapters.chapters.len(), 1);
        assert_eq!(
            chapters.chapters[0].start, 62_005,
            "sscanf reads \"5\" as 5 ms"
        );
        assert_eq!(chapters.chapters[0].tags.get("title"), Some("Intro"));
        assert_eq!(base64_decode(b"aGk="), Some(b"hi".to_vec()));
    }
}
