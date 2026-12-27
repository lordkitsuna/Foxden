//! Container tags and Nero chapters from `udta`/`meta` (ffmpeg's
//! `mov_read_udta_string`, `mov_read_keys`, `mov_read_custom`,
//! `mov_read_chpl`).

use std::collections::BTreeMap;

use crate::ByteCursor;
use crate::CodecName;
use crate::ProbeError;
use crate::attached_picture::PNG_SIGNATURE;
use crate::codec_names;
use crate::id3v1_genres::GENRES;
use crate::mp4::boxes;
use crate::mp4::boxes::FourCc;
use crate::probe_result;
use crate::raw_tags::Mp4Data;
use crate::raw_tags::Mp4Item;

/// A Nero chapter (`chpl`): start in 100 ns units and title.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NeroChapter {
    pub start: i64,
    pub title: String,
}

/// Tags and Nero chapters of a `moov`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MovieMetadata {
    pub tags: BTreeMap<String, String>,
    pub chapters: Vec<NeroChapter>,
    /// `covr` pictures, each an attached-picture stream after the tracks.
    pub covers: Vec<Cover>,
    /// The `ilst` items as stored (pictures left out), for ATL-style tag
    /// reading.
    pub raw_items: Vec<Mp4Item>,
}

/// One `covr` picture (`mov_read_covr`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cover {
    pub codec: CodecName,
    pub data: Vec<u8>,
}

/// The ffmpeg key of an `ilst`/`udta` item type.
fn key_of(kind: &FourCc) -> Option<&'static str> {
    Some(match kind {
        b"aART" => "album_artist",
        b"catg" => "category",
        b"cpil" => "compilation",
        b"cprt" | b"\xa9cpy" => "copyright",
        b"desc" => "description",
        b"disk" => "disc",
        b"gnre" | b"\xa9gen" => "genre",
        b"hdvd" => "hd_video",
        b"keyw" => "keywords",
        b"ldes" => "synopsis",
        b"pcst" => "podcast",
        b"pgap" => "gapless_playback",
        b"purd" => "purchase_date",
        b"rtng" => "rating",
        b"soaa" => "sort_album_artist",
        b"soal" => "sort_album",
        b"soar" => "sort_artist",
        b"soco" => "sort_composer",
        b"sonm" => "sort_name",
        b"sosn" => "sort_show",
        b"stik" => "media_type",
        b"trkn" | b"\xa9trk" => "track",
        b"tven" => "episode_id",
        b"tves" => "episode_sort",
        b"tvnn" => "network",
        b"tvsh" => "show",
        b"tvsn" => "season_number",
        b"\xa9ART" | b"\xa9aut" => "artist",
        b"\xa9PRD" | b"\xa9prd" => "producer",
        b"\xa9alb" => "album",
        b"\xa9chp" => "chapter",
        b"\xa9cmt" | b"\xa9inf" => "comment",
        b"\xa9com" | b"\xa9wrt" => "composer",
        b"\xa9day" => "date",
        b"\xa9dir" => "director",
        b"\xa9dis" => "disclaimer",
        b"\xa9ed1" => "edit_date",
        b"\xa9enc" | b"\xa9swr" | b"\xa9too" => "encoder",
        b"\xa9fmt" => "original_format",
        b"\xa9grp" => "grouping",
        b"\xa9hst" => "host_computer",
        b"\xa9lyr" => "lyrics",
        b"\xa9mak" | b"manu" => "make",
        b"\xa9mod" | b"modl" => "model",
        b"\xa9nam" => "title",
        b"\xa9ope" => "original_artist",
        b"\xa9prf" => "performers",
        b"\xa9req" => "playback_requirements",
        b"\xa9src" => "original_source",
        b"\xa9st3" => "subtitle",
        b"\xa9url" => "URL",
        b"\xa9wrn" => "warning",
        b"\xa9xyz" => "location",
        _ => return None,
    })
}

/// Reads `moov`'s `udta` (and its `meta`) and `meta` boxes.
///
/// # Errors
/// A box header is invalid.
pub fn read(moov: &[u8]) -> Result<MovieMetadata, ProbeError> {
    let mut metadata = MovieMetadata::default();
    for found in boxes::children(moov)? {
        match &found.kind {
            b"udta" => read_udta(found.payload, &mut metadata)?,
            b"meta" => read_meta(found.payload, &mut metadata)?,
            _ => {}
        }
    }
    Ok(metadata)
}

fn read_udta(udta: &[u8], metadata: &mut MovieMetadata) -> Result<(), ProbeError> {
    for item in boxes::children(udta)? {
        match &item.kind {
            b"meta" => read_meta(item.payload, metadata)?,
            b"chpl" => metadata.chapters = read_chpl(item.payload),
            kind => {
                // QuickTime user data text: 16-bit length, 16-bit language.
                let Some(key) = key_of(kind) else { continue };
                let mut cursor = ByteCursor::new(item.payload);
                let (Ok(length), Ok(_)) = (cursor.u16(), cursor.u16()) else {
                    continue;
                };
                if let Ok(text) = cursor.take(usize::from(length)) {
                    metadata
                        .tags
                        .insert(key.to_owned(), String::from_utf8_lossy(text).into_owned());
                }
            }
        }
    }
    Ok(())
}

/// A `meta` full box: `hdlr` (`mdir` iTunes or `mdta` keyed), `keys`,
/// `ilst`. Apple writes it without the version/flags word in QuickTime.
fn read_meta(meta: &[u8], metadata: &mut MovieMetadata) -> Result<(), ProbeError> {
    let body = if meta.get(4..8) == Some(b"hdlr") {
        meta
    } else {
        meta.get(4..).unwrap_or_default()
    };
    let mut keys = Vec::new();
    if let Some(found) = boxes::child(body, b"keys")? {
        let mut cursor = ByteCursor::new(found);
        let _ = cursor.skip(8);
        while let (Ok(size), Ok(_namespace)) = (cursor.u32(), cursor.u32()) {
            let Ok(name) = cursor.take(usize::try_from(size).unwrap_or(0).saturating_sub(8)) else {
                break;
            };
            keys.push(String::from_utf8_lossy(name).into_owned());
        }
    }
    let Some(ilst) = boxes::child(body, b"ilst")? else {
        return Ok(());
    };
    for item in boxes::children(ilst)? {
        if item.kind != *b"covr" {
            metadata.raw_items.push(raw_item(item.kind, item.payload)?);
        }
        let index = usize::try_from(u32::from_be_bytes(item.kind)).unwrap_or(0);
        let key = if item.kind == *b"----" {
            freeform_name(item.payload)?
        } else if !keys.is_empty() && (1..=keys.len()).contains(&index) {
            Some(keys[index - 1].clone())
        } else {
            Some(key_of(&item.kind).map_or_else(|| boxes::fourcc_text(item.kind), str::to_owned))
        };
        let Some(key) = key else { continue };
        if item.kind == *b"covr" || key == "com.apple.quicktime.artwork" {
            metadata.covers.extend(covers(item.payload)?);
            continue;
        }
        if let Some(value) = item_value(&item.kind, item.payload)? {
            metadata.tags.insert(key, value);
        }
    }
    Ok(())
}

/// A `covr` item's pictures: each `data` box in turn, typed JPEG, PNG
/// or BMP (a JPEG or PNG is told apart by its signature).
fn covers(payload: &[u8]) -> Result<Vec<Cover>, ProbeError> {
    let mut found = Vec::new();
    for data in boxes::children(payload)? {
        if data.kind != *b"data" || data.payload.len() < 8 {
            break;
        }
        let data_type = u32::from_be_bytes([
            data.payload[0],
            data.payload[1],
            data.payload[2],
            data.payload[3],
        ]);
        let picture = &data.payload[8..];
        let codec = match data_type {
            0x1B => codec_names::BMP,
            0x0D | 0x0E if picture.starts_with(&PNG_SIGNATURE) => codec_names::PNG,
            0x0D | 0x0E if picture.len() >= 8 => codec_names::MJPEG,
            0x0D => codec_names::MJPEG,
            0x0E => codec_names::PNG,
            _ => continue,
        };
        found.push(Cover {
            codec,
            data: picture.to_vec(),
        });
    }
    Ok(found)
}

/// An item's atom type, `----` strings and `data` boxes.
fn raw_item(kind: FourCc, payload: &[u8]) -> Result<Mp4Item, ProbeError> {
    let text = |name: &[u8; 4]| -> Result<Option<String>, ProbeError> {
        Ok(boxes::child(payload, name)?
            .and_then(|found| found.get(4..))
            .map(|found| found.iter().map(|byte| char::from(*byte)).collect()))
    };
    let freeform = kind == *b"----";
    let mut item = Mp4Item {
        // Latin-1, as ATL reads it: `©nam`.
        atom: kind.iter().map(|byte| char::from(*byte)).collect(),
        mean: if freeform { text(b"mean")? } else { None },
        name: if freeform { text(b"name")? } else { None },
        data: Vec::new(),
    };
    for data in boxes::children(payload)? {
        if data.kind == *b"data" && data.payload.len() >= 8 {
            item.data.push(Mp4Data {
                kind: u32::from_be_bytes([
                    data.payload[0],
                    data.payload[1],
                    data.payload[2],
                    data.payload[3],
                ]),
                value: data.payload[8..].to_vec(),
            });
        }
    }
    Ok(item)
}

/// The `name` of a `----` item (`mean` is ignored, as ffmpeg does).
fn freeform_name(payload: &[u8]) -> Result<Option<String>, ProbeError> {
    Ok(boxes::child(payload, b"name")?
        .and_then(|name| name.get(4..))
        .map(|name| String::from_utf8_lossy(name).into_owned()))
}

/// The text of an item's `data` box by its type and the item's parser.
fn item_value(kind: &FourCc, payload: &[u8]) -> Result<Option<String>, ProbeError> {
    let Some(data) = boxes::child(payload, b"data")? else {
        return Ok(None);
    };
    let mut cursor = ByteCursor::new(data);
    let (Ok(data_type), Ok(_locale)) = (cursor.u32(), cursor.u32()) else {
        return Ok(None);
    };
    let value = cursor.rest();
    Ok(match kind {
        b"trkn" | b"disk" => number_of_total(value),
        b"gnre" => id3v1_genre(value),
        b"cpil" | b"pgap" | b"pcst" | b"hdvd" | b"stik" | b"rtng" | b"akID" | b"egid" => {
            value.first().map(u8::to_string)
        }
        b"tves" | b"tvsn" => value.last().map(u8::to_string),
        _ => match data_type & 0x00FF_FFFF {
            21 | 22 => integer(value, data_type & 0xFF == 21),
            13 | 14 | 27 => None,
            _ => Some(String::from_utf8_lossy(value).into_owned()),
        },
    })
}

/// `gnre` (`mov_metadata_gnre`): a byte ffmpeg skips, then an ID3v1
/// genre number, one-based; numbers past the table give none.
fn id3v1_genre(value: &[u8]) -> Option<String> {
    let genre = usize::from(*value.get(1)?);
    if !(1..GENRES.len()).contains(&genre) {
        return None;
    }
    Some(GENRES[genre - 1].to_owned())
}

/// `trkn`/`disk`: "n" or "n/total".
fn number_of_total(value: &[u8]) -> Option<String> {
    let mut cursor = ByteCursor::new(value);
    cursor.skip(2).ok()?;
    let number = cursor.u16().ok()?;
    let total = cursor.u16().unwrap_or(0);
    Some(if total == 0 {
        number.to_string()
    } else {
        format!("{number}/{total}")
    })
}

fn integer(value: &[u8], signed: bool) -> Option<String> {
    let mut extended = [0_u8; 8];
    let length = value.len().min(8);
    if length == 0 {
        return None;
    }
    let fill = if signed && value[0] & 0x80 != 0 {
        0xFF
    } else {
        0
    };
    extended[..8 - length].fill(fill);
    extended[8 - length..].copy_from_slice(&value[..length]);
    Some(i64::from_be_bytes(extended).to_string())
}

/// `chpl`: version, flags, (a 32-bit field for version 1), a count, then
/// 64-bit starts (100 ns) and Pascal titles.
fn read_chpl(chpl: &[u8]) -> Vec<NeroChapter> {
    let mut cursor = ByteCursor::new(chpl);
    let mut chapters = Vec::new();
    let Ok(version) = cursor.u8() else {
        return chapters;
    };
    if cursor.skip(3).is_err() || (version != 0 && cursor.skip(4).is_err()) {
        return chapters;
    }
    let Ok(count) = cursor.u8() else {
        return chapters;
    };
    for _ in 0..count {
        let (Ok(start), Ok(length)) = (cursor.i64(), cursor.u8()) else {
            break;
        };
        let Ok(title) = cursor.take(usize::from(length)) else {
            break;
        };
        chapters.push(NeroChapter {
            start,
            title: String::from_utf8_lossy(title).into_owned(),
        });
    }
    chapters
}

/// `creation_time` as ffmpeg writes it from seconds since 1904
/// (`2026-11-20T13:57:00.000000Z`).
#[must_use]
pub fn creation_time(seconds_since_1904: u64) -> Option<String> {
    const UNIX_FROM_1904: i64 = 2_082_844_800;
    let unix = i64::try_from(seconds_since_1904).ok()? - UNIX_FROM_1904;
    Some(probe_result::timestamp_text(unix.checked_mul(1_000_000)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creation_times() {
        assert_eq!(
            creation_time(2_082_844_800).as_deref(),
            Some("1970-01-01T00:00:00.000000Z")
        );
        // 2026-11-20 13:57:00 UTC = unix 1795183020.
        assert_eq!(
            creation_time(1_795_183_020 + 2_082_844_800).as_deref(),
            Some("2026-11-20T13:57:00.000000Z")
        );
    }

    #[test]
    fn track_numbers_and_integers() {
        assert_eq!(
            number_of_total(&[0, 0, 0, 3, 0, 10, 0, 0]).as_deref(),
            Some("3/10")
        );
        assert_eq!(
            number_of_total(&[0, 0, 0, 3, 0, 0, 0, 0]).as_deref(),
            Some("3")
        );
        assert_eq!(integer(&[0xFF, 0xFE], true).as_deref(), Some("-2"));
        assert_eq!(integer(&[0x01, 0x00], false).as_deref(), Some("256"));
    }

    #[test]
    fn genre_numbers_are_id3v1_names() {
        // An ilst `gnre` item: a `data` box (type 0, locale 0) of [0, 18].
        let payload = [
            0, 0, 0, 18, b'd', b'a', b't', b'a', 0, 0, 0, 0, 0, 0, 0, 0, 0, 18,
        ];
        assert_eq!(
            item_value(b"gnre", &payload).expect("parses").as_deref(),
            Some("Rock"),
            "one-based"
        );
        assert_eq!(id3v1_genre(&[0, 0]), None, "no genre 0");
        assert_eq!(id3v1_genre(&[0, 192]), None, "past ffmpeg's table");
        assert_eq!(
            id3v1_genre(&[0, 191]).as_deref(),
            Some("Garage Rock"),
            "the last one ffmpeg takes"
        );
    }

    #[test]
    fn nero_chapters() {
        let mut chpl = vec![1, 0, 0, 0, 0, 0, 0, 0, 2];
        chpl.extend_from_slice(&0_i64.to_be_bytes());
        chpl.extend_from_slice(&[5, b'I', b'n', b't', b'r', b'o']);
        chpl.extend_from_slice(&10_000_000_i64.to_be_bytes());
        chpl.extend_from_slice(&[3, b'E', b'n', b'd']);
        let chapters = read_chpl(&chpl);
        assert_eq!(chapters.len(), 2);
        assert_eq!(
            chapters[1],
            NeroChapter {
                start: 10_000_000,
                title: "End".to_owned()
            }
        );
    }
}
