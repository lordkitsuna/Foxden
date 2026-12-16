//! `AtlTrack`: what ATL's `Track` reports for a file, merged from its tag
//! blocks the way `CrossMetadataReader` merges them.

use chrono::DateTime;
use chrono::Datelike;
use chrono::Utc;
use foxden_probe::RawTags;

use crate::metadata::audio_tags::atl_field::AtlField;
use crate::metadata::audio_tags::id3v2_frames;
use crate::metadata::audio_tags::other_tags;
use crate::metadata::audio_tags::tag_data::AdditionalField;
use crate::metadata::audio_tags::tag_data::LyricsSource;
use crate::metadata::audio_tags::tag_data::TagData;

/// The fields `AudioFileProber` reads from ATL. Text fields hold several
/// values joined with U+001F.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AtlTrack {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album_artist: Option<String>,
    pub album: Option<String>,
    pub composer: Option<String>,
    pub genre: Option<String>,
    /// `None` where ATL reports `DateTime.MinValue` (ADR 0012: Jellyfin
    /// stores that as a premiere date of 0001-01-01).
    pub date: Option<DateTime<Utc>>,
    /// The date's year; `None` for ATL's 0.
    pub year: Option<i32>,
    pub track_number: Option<i32>,
    pub disc_number: Option<i32>,
    /// Non-standard fields; the first tag (by priority) with a key wins.
    pub additional: Vec<AdditionalField>,
    pub lyrics: Vec<LyricsSource>,
}

impl AtlTrack {
    /// The value of an additional field.
    #[must_use]
    pub fn additional(&self, key: &str) -> Option<&str> {
        self.additional
            .iter()
            .find(|field| field.key == key)
            .map(|field| field.value.as_str())
    }
}

/// Reads `raw` with ATL's tag priority: ID3v2, APE, the format's own
/// tags, ID3v1. Each field comes from the first tag that has it.
#[must_use]
pub fn atl_track(raw: &RawTags) -> AtlTrack {
    let mut blocks = Vec::new();
    if !raw.id3v2.is_empty() {
        blocks.push(id3v2_frames::read_id3v2(&raw.id3v2));
    }
    if !raw.ape.is_empty() {
        blocks.push(other_tags::read_ape(&raw.ape));
    }
    if !raw.vorbis.is_empty() {
        blocks.push(other_tags::read_vorbis(&raw.vorbis));
    }
    if !raw.mp4.is_empty() {
        blocks.push(other_tags::read_mp4(&raw.mp4));
    }
    if !raw.matroska.is_empty() {
        blocks.push(other_tags::read_matroska(&raw.matroska));
    }
    if let Some(tail) = &raw.id3v1 {
        blocks.push(other_tags::read_id3v1(tail));
    }
    merge(&blocks)
}

fn merge(blocks: &[TagData]) -> AtlTrack {
    let text = |field: AtlField| {
        blocks
            .iter()
            .find_map(|block| block.get(field).filter(|value| !value.is_empty()))
            .map(str::to_owned)
    };
    let date = blocks.iter().find_map(TagData::date);
    let mut additional: Vec<AdditionalField> = Vec::new();
    for block in blocks {
        for field in &block.additional {
            if !additional.iter().any(|known| known.key == field.key) {
                additional.push(field.clone());
            }
        }
    }
    AtlTrack {
        title: text(AtlField::Title),
        artist: text(AtlField::Artist),
        album_artist: text(AtlField::AlbumArtist),
        album: text(AtlField::Album),
        composer: text(AtlField::Composer),
        genre: text(AtlField::Genre),
        date,
        year: date.map(|date| date.year()),
        track_number: blocks.iter().find_map(TagData::track_number),
        disc_number: blocks.iter().find_map(TagData::disc_number),
        additional,
        lyrics: blocks
            .iter()
            .find(|block| !block.lyrics.is_empty())
            .map(|block| block.lyrics.clone())
            .unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use foxden_probe::Id3v2Frame;

    use super::*;

    #[test]
    fn id3v2_before_id3v1_and_first_key_wins() {
        let mut tail = b"TAG".to_vec();
        tail.resize(128, 0);
        tail[3..6].copy_from_slice(b"Old");
        tail[33..39].copy_from_slice(b"Artist");
        let raw = RawTags {
            id3v2: vec![Id3v2Frame {
                version: 3,
                id: "TIT2".to_owned(),
                data: b"\x00New".to_vec(),
            }],
            id3v1: Some(tail),
            ..RawTags::default()
        };
        let track = atl_track(&raw);
        assert_eq!(track.title.as_deref(), Some("New"), "ID3v2 first");
        assert_eq!(
            track.artist.as_deref(),
            Some("Artist"),
            "ID3v1 fills the gap"
        );
    }
}
