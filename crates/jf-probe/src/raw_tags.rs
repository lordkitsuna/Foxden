//! `RawTags`: the tag fields of a file as stored, before any mapping to
//! ffprobe's or ATL's names (ADR 0013). Text is kept as bytes where its
//! decoding depends on the reader's rules.

/// Every tag block a native reader found, in file order per format.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RawTags {
    pub id3v2: Vec<Id3v2Frame>,
    /// The last 128 bytes, when they are an ID3v1 tag.
    pub id3v1: Option<Vec<u8>>,
    pub ape: Vec<ApeItem>,
    /// Vorbis comments (FLAC, Ogg): name and value, names as written.
    pub vorbis: Vec<VorbisField>,
    pub mp4: Vec<Mp4Item>,
    pub matroska: Vec<MatroskaSimpleTag>,
}

impl RawTags {
    /// MP4 `ilst` items alone.
    #[must_use]
    pub fn from_mp4(items: Vec<Mp4Item>) -> Self {
        Self {
            mp4: items,
            ..Self::default()
        }
    }
}

/// An ID3v2 frame with unsynchronisation removed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Id3v2Frame {
    /// Major version of its tag (2, 3 or 4).
    pub version: u8,
    pub id: String,
    pub data: Vec<u8>,
}

/// An APEv2 item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApeItem {
    pub key: String,
    pub flags: u32,
    pub value: Vec<u8>,
}

/// A Vorbis comment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VorbisField {
    pub name: String,
    pub value: String,
}

/// An `ilst` item: its atom type, and for `----` items the `mean` and
/// `name` strings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mp4Item {
    pub atom: String,
    pub mean: Option<String>,
    pub name: Option<String>,
    pub data: Vec<Mp4Data>,
}

/// A `data` atom: its type indicator and payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mp4Data {
    pub kind: u32,
    pub value: Vec<u8>,
}

/// A top-level Matroska `SimpleTag` with the `TargetTypeValue` of its
/// `Tag` (30, a track, when absent, as ATL assumes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatroskaSimpleTag {
    pub target_type: u64,
    pub name: String,
    pub value: String,
}
