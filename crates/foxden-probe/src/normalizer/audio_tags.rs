//! `SetAudioInfoFromTags`: people, album artists, track and disc numbers,
//! label studios and MusicBrainz ids of an audio item.

use std::sync::LazyLock;

use foxden_core::EmbeddedMetadata;
use foxden_core::MetadataProvider;
use foxden_core::Person;
use foxden_core::PersonKind;
use foxden_core::dotnet_text;
use regex::Regex;

use crate::normalizer::media_info_normalizer;
use crate::normalizer::merged_tags::MergedTags;
use crate::normalizer::name_split;
use crate::normalizer::name_split::Commas;
use crate::normalizer::name_split::Featuring;
use crate::normalizer::title_case;

/// Credit tags and the kind each gives, in Jellyfin's order (performers
/// come after the lyricists).
const CREDITS_BEFORE_PERFORMERS: [(&str, PersonKind); 3] = [
    ("composer", PersonKind::Composer),
    ("conductor", PersonKind::Conductor),
    ("lyricist", PersonKind::Lyricist),
];
const CREDITS_AFTER_PERFORMERS: [(&str, PersonKind); 5] = [
    ("writer", PersonKind::Writer),
    ("arranger", PersonKind::Arranger),
    ("engineer", PersonKind::Engineer),
    ("mixer", PersonKind::Mixer),
    ("remixer", PersonKind::Remixer),
];
/// MusicBrainz id tags (Picard's and Vorbis names) per provider.
const MUSICBRAINZ: [(MetadataProvider, &str, &str); 5] = [
    (
        MetadataProvider::MusicBrainzAlbumArtist,
        "MusicBrainz Album Artist Id",
        "MUSICBRAINZ_ALBUMARTISTID",
    ),
    (
        MetadataProvider::MusicBrainzArtist,
        "MusicBrainz Artist Id",
        "MUSICBRAINZ_ARTISTID",
    ),
    (
        MetadataProvider::MusicBrainzAlbum,
        "MusicBrainz Album Id",
        "MUSICBRAINZ_ALBUMID",
    ),
    (
        MetadataProvider::MusicBrainzReleaseGroup,
        "MusicBrainz Release Group Id",
        "MUSICBRAINZ_RELEASEGROUPID",
    ),
    (
        MetadataProvider::MusicBrainzTrack,
        "MusicBrainz Release Track Id",
        "MUSICBRAINZ_RELEASETRACKID",
    ),
];

/// `PerformerRegex`: "Name (instrument)".
static PERFORMER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?<name>.*) \((?<instrument>.*)\)").expect("the performer pattern is valid")
});

/// Fills the audio-only metadata from `tags`.
pub fn apply(tags: &MergedTags, metadata: &mut EmbeddedMetadata) {
    let mut people = Vec::new();
    credits(tags, &CREDITS_BEFORE_PERFORMERS, &mut people);
    if let Some(performers) = non_blank(tags, "performer") {
        for performer in name_split::split_names(performers, Commas::Keep) {
            // Without an instrument it is most likely a band name.
            if let Some(found) = PERFORMER.captures(&performer) {
                people.push(Person {
                    name: found["name"].to_owned(),
                    kind: PersonKind::Actor,
                    role: Some(title_case::title_case(&found["instrument"])),
                });
            }
        }
    }
    credits(tags, &CREDITS_AFTER_PERFORMERS, &mut people);
    metadata.people = people;
    metadata.album_artists =
        match tags.first_non_blank(&["albumartist", "album artist", "album_artist"]) {
            Some(artists) => name_split::split_distinct_artists(
                artists,
                name_split::NAME_DELIMITERS,
                Featuring::Split,
            ),
            None => Vec::new(),
        };
    if metadata.album_artists.is_empty() {
        metadata.album_artists.clone_from(&metadata.artists);
    }
    metadata.index_number = track_or_disc(tags, "track");
    metadata.parent_index_number = track_or_disc(tags, "disc");
    for key in ["organization", "ensemble", "publisher", "label"] {
        media_info_normalizer::fetch_studios(tags, key, metadata);
    }
    for (provider, picard, vorbis) in MUSICBRAINZ {
        let id = first_musicbrainz_id(tags.get(picard))
            .or_else(|| first_musicbrainz_id(tags.get(vorbis)));
        if let Some(id) = id {
            metadata.provider_ids.insert(provider, id);
        }
    }
}

fn non_blank<'a>(tags: &'a MergedTags, key: &str) -> Option<&'a str> {
    tags.get(key).filter(|value| !dotnet_text::is_blank(value))
}

/// People of each kind from their tag, names split without commas.
fn credits(tags: &MergedTags, kinds: &[(&str, PersonKind)], people: &mut Vec<Person>) {
    for (key, kind) in kinds {
        if let Some(names) = non_blank(tags, key) {
            for name in name_split::split_names(names, Commas::Keep) {
                people.push(Person::new(name, *kind));
            }
        }
    }
}

/// `GetDictionaryTrackOrDiscNumber`: "3" or "3/12".
fn track_or_disc(tags: &MergedTags, key: &str) -> Option<i32> {
    let value = tags.get(key)?;
    dotnet_text::parse_int(value.split('/').next().unwrap_or_default())
}

/// `GetMultipleMusicBrainzId`: the first of `/`-separated ids.
fn first_musicbrainz_id(value: Option<&str>) -> Option<String> {
    let value = value.filter(|value| !dotnet_text::is_blank(value))?;
    name_split::split_trimmed(value, &['/']).into_iter().next()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    fn apply_tags(pairs: &[(&str, &str)], artists: &[&str]) -> EmbeddedMetadata {
        let mut map = BTreeMap::new();
        for (key, value) in pairs {
            map.insert((*key).to_owned(), (*value).to_owned());
        }
        let mut metadata = EmbeddedMetadata {
            artists: artists.iter().map(|artist| (*artist).to_owned()).collect(),
            index_number: Some(99),
            ..EmbeddedMetadata::default()
        };
        apply(&MergedTags::new(&[&map]), &mut metadata);
        metadata
    }

    #[test]
    fn people_in_order() {
        let metadata = apply_tags(
            &[
                ("REMIXER", "Rem"),
                ("composer", "Bach; Handel"),
                ("performer", "Ann (lead VOCALS); Band Name; Bob (GUITAR)"),
            ],
            &[],
        );
        let people: Vec<(&str, PersonKind, Option<&str>)> = metadata
            .people
            .iter()
            .map(|person| (person.name.as_str(), person.kind, person.role.as_deref()))
            .collect();
        assert_eq!(
            people,
            [
                ("Bach", PersonKind::Composer, None),
                ("Handel", PersonKind::Composer, None),
                ("Ann", PersonKind::Actor, Some("Lead VOCALS")),
                ("Bob", PersonKind::Actor, Some("GUITAR")),
                ("Rem", PersonKind::Remixer, None),
            ]
        );
    }

    #[test]
    fn numbers_artists_studios_ids() {
        let metadata = apply_tags(
            &[
                ("track", "4/12"),
                ("label", "Label, Artist A"),
                ("publisher", "Publisher"),
                ("musicbrainz_albumid", " / abc / def"),
            ],
            &["Artist A"],
        );
        assert_eq!(metadata.index_number, Some(4));
        assert_eq!(metadata.parent_index_number, None);
        assert_eq!(
            metadata.album_artists,
            ["Artist A"],
            "falls back to the artists"
        );
        assert_eq!(
            metadata.studios,
            ["Label"],
            "the last studio tag wins, minus artists"
        );
        assert_eq!(
            metadata
                .provider_ids
                .get(&MetadataProvider::MusicBrainzAlbum)
                .map(String::as_str),
            Some("abc")
        );
        let untracked = apply_tags(&[], &[]);
        assert_eq!(untracked.index_number, None, "replaces the episode number");
    }
}
