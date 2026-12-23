//! `MatroskaTag`: a `Tag` element, and its conversion into ffmpeg metadata
//! (`matroska_convert_tag`).

use std::collections::BTreeMap;

use crate::ProbeError;
use crate::matroska::element;
use crate::matroska::ids;

/// How deep `SimpleTag`s nest at most: ffmpeg's `EBML_MAX_DEPTH` (16
/// levels) less `Segment`, `Tags`, `Tag` and the outer `SimpleTag`.
/// Deeper ones are dropped: each level costs a file only a few bytes, so
/// without a limit a small file would overflow the stack (and abort the
/// server) while it is probed.
const MAX_NESTING: usize = 12;

/// What a tag applies to; all zero/`None` is the whole file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TagTarget {
    /// `TargetType` ("MOVIE", "ALBUM", ...), a key prefix for file tags.
    pub kind: Option<String>,
    /// `TargetTypeValue` (30 track, 50 album...).
    pub type_value: Option<u64>,
    pub track_uid: u64,
    pub chapter_uid: u64,
    pub attachment_uid: u64,
}

/// A `SimpleTag`, with its nested tags.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SimpleTag {
    pub name: Option<String>,
    pub string: Option<String>,
    /// "und" when absent.
    pub language: String,
    pub default: bool,
    pub nested: Vec<SimpleTag>,
}

/// One `Tag`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MatroskaTag {
    pub target: TagTarget,
    pub simple: Vec<SimpleTag>,
}

impl MatroskaTag {
    /// The tags of a `Tags` element's data.
    ///
    /// # Errors
    /// An element is invalid.
    pub fn parse_all(data: &[u8]) -> Result<Vec<Self>, ProbeError> {
        let mut tags = Vec::new();
        for tag in element::elements(data)?
            .iter()
            .filter(|found| found.id == ids::TAG)
        {
            let children = element::elements(tag.data)?;
            let mut target = TagTarget::default();
            if let Some(targets) = element::last(&children, ids::TARGETS) {
                let targets = element::elements(targets)?;
                let uid = |id| element::last(&targets, id).map_or(0, element::unsigned);
                target = TagTarget {
                    kind: element::last(&targets, ids::TARGET_TYPE).map(element::text),
                    type_value: element::last(&targets, ids::TARGET_TYPE_VALUE)
                        .map(element::unsigned),
                    track_uid: uid(ids::TAG_TRACK_UID),
                    chapter_uid: uid(ids::TAG_CHAPTER_UID),
                    attachment_uid: uid(ids::TAG_ATTACHMENT_UID),
                };
            }
            let simple = children
                .iter()
                .filter(|found| found.id == ids::SIMPLE_TAG)
                .map(|found| SimpleTag::parse(found.data, 0))
                .collect::<Result<_, _>>()?;
            tags.push(Self { target, simple });
        }
        Ok(tags)
    }
}

impl SimpleTag {
    /// A `SimpleTag` `depth` levels inside another; its nested tags are
    /// dropped at [`MAX_NESTING`].
    fn parse(data: &[u8], depth: usize) -> Result<Self, ProbeError> {
        let children = element::elements(data)?;
        let default = element::last(&children, ids::TAG_DEFAULT)
            .or_else(|| element::last(&children, ids::TAG_DEFAULT_BUG))
            .is_some_and(|data| element::unsigned(data) != 0);
        Ok(Self {
            name: element::last(&children, ids::TAG_NAME).map(element::text),
            string: element::last(&children, ids::TAG_STRING).map(element::text),
            language: element::last(&children, ids::TAG_LANGUAGE)
                .map_or_else(|| "und".to_owned(), element::text),
            default,
            nested: if depth < MAX_NESTING {
                children
                    .iter()
                    .filter(|found| found.id == ids::SIMPLE_TAG)
                    .map(|found| Self::parse(found.data, depth + 1))
                    .collect::<Result<_, _>>()?
            } else {
                Vec::new()
            },
        })
    }
}

/// Adds `tags` to `metadata` as ffmpeg names them: nested names joined with
/// `/`, `-<lang>` appended for a language other than "und" (and the plain
/// name too when the tag is the default), keys case-insensitive, and the
/// generic names for `LEAD_PERFORMER` and `PART_NUMBER`.
pub fn convert(tags: &[SimpleTag], metadata: &mut BTreeMap<String, String>, prefix: Option<&str>) {
    for tag in tags {
        let Some(name) = &tag.name else { continue };
        let key = prefix.map_or_else(|| name.clone(), |prefix| format!("{prefix}/{name}"));
        let language = (tag.language != "und").then_some(tag.language.as_str());
        if tag.default || language.is_none() {
            set(metadata, &key, tag.string.as_deref());
            convert(&tag.nested, metadata, Some(&key));
        }
        if let Some(language) = language {
            let key = format!("{key}-{language}");
            set(metadata, &key, tag.string.as_deref());
            convert(&tag.nested, metadata, Some(&key));
        }
    }
    for (native, generic) in [("LEAD_PERFORMER", "performer"), ("PART_NUMBER", "track")] {
        if let Some(key) = find(metadata, native)
            && let Some(value) = metadata.remove(&key)
        {
            set(metadata, generic, Some(&value));
        }
    }
}

/// `av_dict_set`: replaces any key equal ignoring ASCII case (the new
/// spelling wins); no value removes it.
pub fn set(metadata: &mut BTreeMap<String, String>, key: &str, value: Option<&str>) {
    if let Some(existing) = find(metadata, key) {
        metadata.remove(&existing);
    }
    if let Some(value) = value {
        metadata.insert(key.to_owned(), value.to_owned());
    }
}

fn find(metadata: &BTreeMap<String, String>, key: &str) -> Option<String> {
    metadata
        .keys()
        .find(|existing| existing.eq_ignore_ascii_case(key))
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn simple(name: &str, value: &str, language: &str) -> SimpleTag {
        SimpleTag {
            name: Some(name.to_owned()),
            string: Some(value.to_owned()),
            language: language.to_owned(),
            ..SimpleTag::default()
        }
    }

    #[test]
    fn names_languages_and_case() {
        let mut metadata = BTreeMap::new();
        set(&mut metadata, "title", Some("From Info"));
        let mut nested = simple("ARTIST", "Band", "und");
        nested.nested.push(simple("SORT_WITH", "Band, The", "und"));
        convert(
            &[
                simple("TITLE", "From Tags", "und"),
                simple("SUBTITLE", "Untertitel", "ger"),
                nested,
                simple("LEAD_PERFORMER", "Someone", "und"),
            ],
            &mut metadata,
            None,
        );
        assert_eq!(
            metadata.get("TITLE").map(String::as_str),
            Some("From Tags"),
            "case-insensitive replace"
        );
        assert!(!metadata.contains_key("title"));
        assert_eq!(
            metadata.get("SUBTITLE-ger").map(String::as_str),
            Some("Untertitel")
        );
        assert!(
            !metadata.contains_key("SUBTITLE"),
            "not default: language key only"
        );
        assert_eq!(
            metadata.get("ARTIST/SORT_WITH").map(String::as_str),
            Some("Band, The")
        );
        assert_eq!(
            metadata.get("performer").map(String::as_str),
            Some("Someone")
        );
    }

    #[test]
    fn deep_nesting_is_cut_not_followed() {
        // A Tag holding SimpleTags nested 100 000 deep, each of unknown
        // size (runs to its parent's end): 3 bytes a level.
        let levels = 100_000;
        let mut data = vec![0x73, 0x73, 0xFF];
        for _ in 0..levels {
            data.extend_from_slice(&[0x67, 0xC8, 0xFF]);
        }
        data.extend_from_slice(&[0x45, 0xA3, 0x81, b'X']);
        let tags = MatroskaTag::parse_all(&data).expect("parses");
        let mut depth = 0;
        let mut tag = &tags[0].simple[0];
        while let Some(inner) = tag.nested.first() {
            depth += 1;
            tag = inner;
        }
        assert_eq!(depth, MAX_NESTING, "nested tags are kept to the limit");
    }
}
