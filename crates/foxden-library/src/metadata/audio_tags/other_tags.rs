//! ID3v1, APEv2, Vorbis comment, MP4 and Matroska tags into [`TagData`]
//! blocks, decoded as ATL's readers decode them.

use foxden_probe::ApeItem;
use foxden_probe::MatroskaSimpleTag;
use foxden_probe::Mp4Item;
use foxden_probe::VorbisField;

use crate::metadata::audio_tags::atl_field;
use crate::metadata::audio_tags::atl_field::AtlField;
use crate::metadata::audio_tags::atl_genres::GENRES;
use crate::metadata::audio_tags::tag_data::SEPARATOR;
use crate::metadata::audio_tags::tag_data::TagData;

/// MP4's default freeform namespace.
const ITUNES: &str = "com.apple.iTunes";

/// An ID3v1 tag (the file's last 128 bytes).
#[must_use]
pub fn read_id3v1(tail: &[u8]) -> TagData {
    let mut tag = TagData::default();
    if tail.len() != 128 {
        return tag;
    }
    let text = |range: std::ops::Range<usize>| -> String {
        tail[range]
            .iter()
            .filter(|byte| **byte != 0)
            .map(|byte| char::from(*byte))
            .collect()
    };
    tag.set("", Some(AtlField::Title), text(3..33));
    tag.set("", Some(AtlField::Artist), text(33..63));
    tag.set("", Some(AtlField::Album), text(63..93));
    tag.set("", Some(AtlField::RecordingYear), text(93..97));
    // ID3v1.1: a zero byte then the track number end the comment.
    if tail[125] == 0 && tail[126] != 0 {
        tag.set("", Some(AtlField::TrackNumber), tail[126].to_string());
    }
    let genre = GENRES
        .get(usize::from(tail[127]))
        .copied()
        .unwrap_or_default();
    tag.set("", Some(AtlField::Genre), genre.to_owned());
    tag
}

/// APEv2 items: keys trimmed and uppercased, UTF-8 values with NULs as
/// value separators; pictures skipped.
#[must_use]
pub fn read_ape(items: &[ApeItem]) -> TagData {
    let mut tag = TagData::default();
    for item in items {
        let key = item.key.trim().to_uppercase();
        if item.value.is_empty() || key.starts_with("COVER ART") {
            continue;
        }
        let text = String::from_utf8_lossy(&item.value);
        let value = text
            .trim_end_matches('\0')
            .replace('\0', &SEPARATOR.to_string())
            .trim()
            .to_owned();
        tag.set(&key, atl_field::ape(&key), value);
    }
    tag
}

/// Vorbis comments: names uppercased, values trimmed; a repeated name
/// joins its values (lyrics are concatenated).
#[must_use]
pub fn read_vorbis(fields: &[VorbisField]) -> TagData {
    let mut grouped: Vec<(String, String)> = Vec::new();
    for field in fields {
        let name = field.name.to_uppercase();
        if name == "METADATA_BLOCK_PICTURE" || name == "COVERART" || name.starts_with("CHAPTER") {
            continue;
        }
        let value = field.value.trim();
        match grouped.iter_mut().find(|(known, _)| *known == name) {
            Some((_, joined))
                if atl_field::vorbis(&name) == Some(AtlField::LyricsUnsynchronized) =>
            {
                joined.push_str(value);
            }
            Some((_, joined)) => {
                joined.push(SEPARATOR);
                joined.push_str(value);
            }
            None => grouped.push((name, value.to_owned())),
        }
    }
    let mut tag = TagData::default();
    for (name, value) in grouped {
        tag.set(&name, atl_field::vorbis(&name), value);
    }
    tag
}

/// MP4 `ilst` items; `----` items are keyed by their name (with
/// `----:mean:` in front outside the iTunes namespace), and consecutive
/// ones with the same key are joined.
#[must_use]
pub fn read_mp4(items: &[Mp4Item]) -> TagData {
    let mut entries: Vec<(String, String)> = Vec::new();
    let mut previous_freeform: Option<String> = None;
    for item in items {
        let freeform = item.atom == "----";
        let key = if freeform {
            let name = item.name.clone().unwrap_or_default();
            match item.mean.as_deref() {
                Some(mean) if !mean.eq_ignore_ascii_case(ITUNES) => format!("----:{mean}:{name}"),
                _ => name,
            }
        } else {
            item.atom.clone()
        };
        let mut values = Vec::new();
        for data in &item.data {
            if let Some(value) = mp4_value(&item.atom, data.kind & 0xFF, &data.value) {
                values.push(value);
            }
        }
        if values.is_empty() {
            previous_freeform = None;
            continue;
        }
        let value = values.join(&SEPARATOR.to_string());
        if freeform
            && previous_freeform.as_deref() == Some(key.as_str())
            && let Some((_, joined)) = entries.last_mut()
        {
            joined.push(SEPARATOR);
            joined.push_str(&value);
            continue;
        }
        previous_freeform = freeform.then(|| key.clone());
        entries.push((key, value));
    }
    let mut tag = TagData::default();
    for (key, value) in entries {
        tag.set(&key, atl_field::mp4(&key), value);
    }
    tag
}

/// A `data` atom's value by its class: UTF-8, integers, `trkn`/`disk`
/// pairs, `gnre` genre numbers; pictures and unknown classes give none.
fn mp4_value(atom: &str, class: u32, value: &[u8]) -> Option<String> {
    let number = |bytes: &[u8], signed: bool| -> Option<String> {
        let width = bytes.len().min(4);
        let mut raw = 0_u32;
        for byte in &bytes[..width] {
            raw = (raw << 8) | u32::from(*byte);
        }
        if !signed {
            return Some(raw.to_string());
        }
        let shift = 32 - 8 * u32::try_from(width).ok()?;
        #[expect(
            clippy::cast_possible_wrap,
            reason = "sign extension of a big-endian integer"
        )]
        let signed_value = if shift == 32 {
            0
        } else {
            ((raw << shift) as i32) >> shift
        };
        Some(signed_value.to_string())
    };
    match class {
        1 => Some(String::from_utf8_lossy(value).into_owned()),
        21 if !value.is_empty() => number(value, true),
        22 if !value.is_empty() => number(value, false),
        0 if (atom == "trkn" || atom == "disk") && value.len() >= 6 => {
            let number = u16::from_be_bytes([value[2], value[3]]);
            let total = u16::from_be_bytes([value[4], value[5]]);
            Some(format!("{number}/{total}"))
        }
        0 if atom == "gnre" && value.len() >= 2 => {
            let index = usize::from(u16::from_be_bytes([value[0], value[1]]));
            Some(
                index
                    .checked_sub(1)
                    .and_then(|index| GENRES.get(index))
                    .copied()
                    .unwrap_or_default()
                    .to_owned(),
            )
        }
        _ => None,
    }
}

/// Matroska SimpleTags as `<target>.<lowercase name>`; target types ATL
/// does not know make its read fail, so those tags are left out.
#[must_use]
pub fn read_matroska(tags: &[MatroskaSimpleTag]) -> TagData {
    let mut tag = TagData::default();
    for simple in tags {
        let prefix = match simple.target_type {
            10 => "shot",
            20 => "movement",
            30 => "track",
            40 => "session",
            50 => "album",
            60 => "volume",
            70 => "collection",
            _ => continue,
        };
        let key = format!("{prefix}.{}", simple.name.to_lowercase());
        tag.set(&key, atl_field::matroska(&key), simple.value.clone());
    }
    tag
}

#[cfg(test)]
mod tests {
    use foxden_probe::Mp4Data;

    use super::*;

    #[test]
    fn vorbis_repeats_join() {
        let field = |name: &str, value: &str| VorbisField {
            name: name.to_owned(),
            value: value.to_owned(),
        };
        let tag = read_vorbis(&[
            field("artist", "A"),
            field("ARTIST", " B "),
            field("musicbrainz_albumid", "x"),
        ]);
        assert_eq!(tag.get(AtlField::Artist), Some("A\u{1f}B"));
        assert_eq!(tag.additional[0].key, "MUSICBRAINZ_ALBUMID");
    }

    #[test]
    fn mp4_items() {
        let item = |atom: &str, name: Option<&str>, kind: u32, value: &[u8]| Mp4Item {
            atom: atom.to_owned(),
            mean: name.map(|_| ITUNES.to_owned()),
            name: name.map(str::to_owned),
            data: vec![Mp4Data {
                kind,
                value: value.to_vec(),
            }],
        };
        let tag = read_mp4(&[
            item("trkn", None, 0, &[0, 0, 0, 4, 0, 12, 0, 0]),
            item("gnre", None, 0, &[0, 18]),
            item("----", Some("ARTISTS"), 1, b"A"),
            item("----", Some("ARTISTS"), 1, b"B"),
        ]);
        assert_eq!(tag.track_number(), Some(4));
        assert_eq!(tag.get(AtlField::Genre), Some("Rock"), "gnre is one-based");
        assert_eq!(tag.additional[0].value, "A\u{1f}B");
    }

    #[test]
    fn matroska_and_id3v1() {
        let simple = |target_type: u64, name: &str, value: &str| MatroskaSimpleTag {
            target_type,
            name: name.to_owned(),
            value: value.to_owned(),
        };
        let tag = read_matroska(&[
            simple(50, "ARTIST", "Band"),
            simple(30, "MUSICBRAINZ_ALBUMID", "m"),
        ]);
        assert_eq!(tag.get(AtlField::AlbumArtist), Some("Band"));
        assert_eq!(tag.additional[0].key, "track.musicbrainz_albumid");
        let mut tail = b"TAG".to_vec();
        tail.resize(128, 0);
        tail[3..8].copy_from_slice(b"Title");
        tail[126] = 7;
        tail[127] = 17;
        let old = read_id3v1(&tail);
        assert_eq!(
            (
                old.get(AtlField::Title),
                old.track_number(),
                old.get(AtlField::Genre)
            ),
            (Some("Title"), Some(7), Some("Rock"))
        );
    }
}
