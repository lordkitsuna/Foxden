//! `read_audio_tags`: the port of `AudioFileProber.FetchDataFromTags`,
//! turning ATL's view of a file's tags (with the probe's metadata as the
//! fallback) into item values. Whether they replace or only fill an
//! item's current values (`ReplaceAllMetadata`, locked fields) is decided
//! when merging (P6.6).

use chrono::DateTime;
use chrono::NaiveDate;
use chrono::Utc;
use jf_core::EmbeddedMetadata;
use jf_core::MetadataProvider;
use jf_core::Person;
use jf_core::PersonKind;
use jf_core::ProviderIds;
use jf_core::ordinal_ignore_case;

use crate::metadata::audio_tags::atl_track::AtlTrack;
use crate::metadata::audio_tags::embedded_lyrics;
use crate::metadata::audio_tags::tag_data::SEPARATOR;
use crate::metadata::nfo_data::NfoPerson;
use crate::metadata::people_list;

/// MusicBrainz ids: provider, Vorbis/APE name, Picard (ID3v2/MP4) name.
const MUSICBRAINZ: [(MetadataProvider, &str, &str); 5] = [
    (
        MetadataProvider::MusicBrainzArtist,
        "MUSICBRAINZ_ARTISTID",
        "MusicBrainz Artist Id",
    ),
    (
        MetadataProvider::MusicBrainzAlbumArtist,
        "MUSICBRAINZ_ALBUMARTISTID",
        "MusicBrainz Album Artist Id",
    ),
    (
        MetadataProvider::MusicBrainzAlbum,
        "MUSICBRAINZ_ALBUMID",
        "MusicBrainz Album Id",
    ),
    (
        MetadataProvider::MusicBrainzReleaseGroup,
        "MUSICBRAINZ_RELEASEGROUPID",
        "MusicBrainz Release Group Id",
    ),
    (
        MetadataProvider::MusicBrainzTrack,
        "MUSICBRAINZ_RELEASETRACKID",
        "MusicBrainz Release Track Id",
    ),
];

/// The library options the tag reader honours.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AudioTagOptions {
    /// `PreferNonstandardArtistsTag`: ARTISTS/ALBUMARTISTS fields first.
    pub prefer_nonstandard_artists: bool,
    /// `UseCustomTagDelimiters` with `CustomTagDelimiters` (single
    /// characters; NUL is always added) and `DelimiterWhitelist`.
    pub custom_delimiters: Option<CustomDelimiters>,
}

/// Extra characters that split artist, genre and id values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomDelimiters {
    pub delimiters: Vec<char>,
    /// Names never split (Jellyfin's default is empty).
    pub whitelist: Vec<String>,
}

impl CustomDelimiters {
    /// `GetCustomTagDelimiters`: the one-character entries of `delimiters`
    /// (Jellyfin's default is `/ | ; \`), and NUL.
    #[must_use]
    pub fn new(delimiters: &[String], whitelist: Vec<String>) -> Self {
        let mut characters: Vec<char> = Vec::new();
        for delimiter in delimiters {
            let mut chars = delimiter.chars();
            if let (Some(single), None) = (chars.next(), chars.next()) {
                characters.push(single);
            }
        }
        characters.push('\0');
        Self {
            delimiters: characters,
            whitelist,
        }
    }

    /// `SplitWithCustomDelimiter`: whitelisted names (removed from the
    /// text), then the rest split, trimmed and distinct by name.
    fn split(&self, value: &str) -> Vec<String> {
        let mut items = Vec::new();
        let mut rest = value.to_owned();
        for name in &self.whitelist {
            if name.trim().is_empty() {
                continue;
            }
            let removed = ordinal_ignore_case::replace(&rest, name, "");
            if !ordinal_ignore_case::eq(&removed, &rest) {
                items.push(name.clone());
            }
            rest = removed;
        }
        let mut parts = Vec::new();
        for part in rest.split(self.delimiters.as_slice()) {
            let part = part.trim();
            if !part.is_empty() {
                parts.push(part.to_owned());
            }
        }
        items.extend(distinct_names(parts));
        items
    }
}

/// What a file's tags give an audio item.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AudioTags {
    pub name: Option<String>,
    pub album: Option<String>,
    pub index_number: Option<i32>,
    pub parent_index_number: Option<i32>,
    pub premiere_date: Option<DateTime<Utc>>,
    pub production_year: Option<i32>,
    /// Album artists, artists and composers, merged as Jellyfin does.
    pub people: Vec<Person>,
    /// Performers (empty values dropped, ADR 0012).
    pub artists: Vec<String>,
    /// Album artists, falling back to the performers.
    pub album_artists: Vec<String>,
    pub genres: Vec<String>,
    /// `REPLAYGAIN_TRACK_GAIN` in dB.
    pub normalization_gain: Option<f32>,
    /// MusicBrainz ids.
    pub provider_ids: ProviderIds,
    /// Lyrics to extract to an `.lrc` file.
    pub lyrics: Option<String>,
}

/// Reads `track`, falling back to the probe's tag metadata.
#[must_use]
pub fn read_audio_tags(
    track: &AtlTrack,
    probe: &EmbeddedMetadata,
    options: &AudioTagOptions,
) -> AudioTags {
    let sanitized = |value: Option<&str>| {
        value
            .filter(|value| !value.is_empty())
            .map(truncate_at_null)
    };
    let title = sanitized(
        track
            .title
            .as_deref()
            .or(probe.name.as_deref())
            .map(str::trim),
    );
    let album = sanitized(
        track
            .album
            .as_deref()
            .or(probe.album.as_deref())
            .map(str::trim),
    );
    let year = track.year.or(probe.production_year);
    let mut tags = AudioTags {
        name: title.filter(|title| !title.is_empty()),
        album,
        index_number: track.track_number.or(probe.index_number),
        parent_index_number: track.disc_number.or(probe.parent_index_number),
        premiere_date: track.date,
        production_year: year,
        ..AudioTags::default()
    };
    if tags.premiere_date.is_none() {
        tags.premiere_date = year
            .and_then(|year| NaiveDate::from_ymd_opt(year, 1, 1))
            .and_then(|date| date.and_hms_opt(0, 0, 0))
            .map(|date| date.and_utc());
    }
    read_people(track, options, &mut tags);
    tags.genres = genres(sanitized(track.genre.as_deref()).as_deref(), options);
    tags.normalization_gain =
        additional(track, "REPLAYGAIN_TRACK_GAIN").and_then(|gain| gain_db(&gain));
    read_musicbrainz(track, options, &mut tags.provider_ids);
    tags.lyrics = embedded_lyrics::embedded_lyrics(&track.lyrics);
    tags
}

/// Album artists, performers and composers.
fn read_people(track: &AtlTrack, options: &AudioTagOptions, tags: &mut AudioTags) {
    let split = |nonstandard: &str, standard: Option<&String>| -> Vec<String> {
        let mut values: Vec<String> = Vec::new();
        if options.prefer_nonstandard_artists
            && let Some(found) = additional(track, nonstandard)
        {
            values = found.split(SEPARATOR).map(str::to_owned).collect();
        }
        if values.is_empty()
            && let Some(standard) = standard
                .map(|value| truncate_at_null(value))
                .filter(|value| !value.is_empty())
        {
            values = standard.split(SEPARATOR).map(str::to_owned).collect();
        }
        if let Some(custom) = &options.custom_delimiters {
            values = values
                .iter()
                .flat_map(|value| custom.split(value))
                .collect();
        }
        values
    };
    let album_artists = split("ALBUMARTISTS", track.album_artist.as_ref());
    let performers = split("ARTISTS", track.artist.as_ref());
    let mut people: Vec<NfoPerson> = Vec::new();
    let composer = track
        .composer
        .as_deref()
        .map(truncate_at_null)
        .unwrap_or_default();
    let composers: Vec<String> = composer.split(SEPARATOR).map(str::to_owned).collect();
    for (names, kind) in [
        (&album_artists, PersonKind::AlbumArtist),
        (&performers, PersonKind::Artist),
        (&composers, PersonKind::Composer),
    ] {
        for name in names.iter().filter(|name| !name.trim().is_empty()) {
            people_list::add_person(
                &mut people,
                NfoPerson {
                    person: Person::new(name.clone(), kind),
                    sort_order: None,
                    image_url: None,
                },
            );
        }
    }
    tags.people = people.into_iter().map(|entry| entry.person).collect();
    tags.artists = performers
        .into_iter()
        .filter(|name| !name.trim().is_empty())
        .collect();
    tags.album_artists = album_artists
        .into_iter()
        .filter(|name| !name.trim().is_empty())
        .collect();
    if tags.album_artists.is_empty() {
        tags.album_artists.clone_from(&tags.artists);
    }
}

/// Genres: split, distinct ignoring case, custom delimiters, trimmed,
/// distinct again.
fn genres(genre: Option<&str>, options: &AudioTagOptions) -> Vec<String> {
    let Some(genre) = genre else {
        return Vec::new();
    };
    let mut values = distinct_ignore_case(genre.split(SEPARATOR).map(str::to_owned).collect());
    if let Some(custom) = &options.custom_delimiters {
        values = values
            .iter()
            .flat_map(|value| custom.split(value))
            .collect();
    }
    distinct_ignore_case(values.iter().map(|value| value.trim().to_owned()).collect())
}

/// MusicBrainz ids: the Vorbis-style name, else the Picard name (an empty
/// value under the first name stops the search, as in Jellyfin); the
/// recording id falls back to a MusicBrainz UFID.
fn read_musicbrainz(track: &AtlTrack, options: &AudioTagOptions, ids: &mut ProviderIds) {
    let lookup =
        |first: &str, second: &str| additional(track, first).or_else(|| additional(track, second));
    for (provider, vorbis, picard) in MUSICBRAINZ {
        if let Some(tag) = lookup(vorbis, picard).filter(|tag| !tag.is_empty()) {
            let mut id = tag.split(SEPARATOR).next().map(str::to_owned);
            if let (Some(value), Some(custom)) = (id.as_deref(), &options.custom_delimiters) {
                id = custom.split(value).into_iter().next();
            }
            if let Some(id) = id {
                ids.set(provider.as_str(), &id);
            }
        }
    }
    let recording = MetadataProvider::MusicBrainzRecording.as_str();
    match lookup("MUSICBRAINZ_TRACKID", "MusicBrainz Track Id").filter(|id| !id.is_empty()) {
        Some(id) => {
            ids.set(recording, &id);
        }
        None => {
            if let Some((owner, identifier)) = ufid(track)
                && ordinal_ignore_case::replace(&owner, "musicbrainz.org", "") != owner
            {
                ids.set(recording, &identifier);
            }
        }
    }
}

/// `TryGetSanitizedUFIDFields`: "owner\0identifier".
fn ufid(track: &AtlTrack) -> Option<(String, String)> {
    let value = raw_additional(track, "UFID").filter(|value| !value.is_empty())?;
    let parts: Vec<&str> = value.split('\0').collect();
    let [owner, identifier] = parts.as_slice() else {
        return None;
    };
    Some((owner.to_string(), identifier.to_string()))
        .filter(|(owner, identifier)| !owner.is_empty() && !identifier.is_empty())
}

/// `TryGetSanitizedAdditionalFields`: the field (or Matroska's
/// `track.<name>`), cut at a NUL; `Some("")` when present but empty.
fn additional(track: &AtlTrack, key: &str) -> Option<String> {
    raw_additional(track, key).map(|value| truncate_at_null(&value))
}

fn raw_additional(track: &AtlTrack, key: &str) -> Option<String> {
    let fallback = format!("track.{}", key.trim().replace(' ', "_").to_lowercase());
    track
        .additional(key)
        .or_else(|| track.additional(&fallback))
        .map(str::to_owned)
}

/// A ReplayGain value with an optional "dB" suffix.
fn gain_db(text: &str) -> Option<f32> {
    let length = text.len();
    let value = if length >= 2
        && text.is_char_boundary(length - 2)
        && text[length - 2..].eq_ignore_ascii_case("db")
    {
        text[..length - 2].trim()
    } else {
        text
    };
    jf_core::dotnet_text::parse_float(value).filter(|gain| gain.is_finite())
}

fn truncate_at_null(text: &str) -> String {
    text.split('\0').next().unwrap_or_default().to_owned()
}

/// `DistinctNames`: first of names equal without diacritics, ignoring case.
fn distinct_names(names: Vec<String>) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    let mut distinct = Vec::new();
    for name in names {
        let key = ordinal_ignore_case::fold(&jf_core::remove_diacritics(&name));
        if !seen.contains(&key) {
            seen.push(key);
            distinct.push(name);
        }
    }
    distinct
}

fn distinct_ignore_case(values: Vec<String>) -> Vec<String> {
    let mut distinct: Vec<String> = Vec::new();
    for value in values {
        if !distinct
            .iter()
            .any(|known| ordinal_ignore_case::eq(known, &value))
        {
            distinct.push(value);
        }
    }
    distinct
}
