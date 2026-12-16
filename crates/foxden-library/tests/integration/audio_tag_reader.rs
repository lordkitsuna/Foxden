//! `read_audio_tags`, the `AudioFileProber.FetchDataFromTags` port.

use foxden_core::EmbeddedMetadata;
use foxden_core::PersonKind;
use foxden_library::metadata;
use foxden_library::metadata::AdditionalField;
use foxden_library::metadata::AtlTrack;
use foxden_library::metadata::AudioTagOptions;
use foxden_library::metadata::CustomDelimiters;

fn field(key: &str, value: &str) -> AdditionalField {
    AdditionalField {
        key: key.to_owned(),
        value: value.to_owned(),
    }
}

fn people(tags: &metadata::AudioTags) -> Vec<(&str, PersonKind)> {
    tags.people
        .iter()
        .map(|person| (person.name.as_str(), person.kind))
        .collect()
}

#[test]
fn tags_with_probe_fallback() {
    let track = AtlTrack {
        artist: Some("A\u{1f}B\u{1f} ".to_owned()),
        composer: Some("C".to_owned()),
        genre: Some("Rock\u{1f}rock\u{1f} Pop ".to_owned()),
        track_number: Some(4),
        additional: vec![field("REPLAYGAIN_TRACK_GAIN", "-6.5 dB")],
        ..AtlTrack::default()
    };
    let probe = EmbeddedMetadata {
        name: Some(" Probe title ".to_owned()),
        album: Some("Album\0junk".to_owned()),
        production_year: Some(1999),
        parent_index_number: Some(2),
        ..EmbeddedMetadata::default()
    };
    let tags = metadata::read_audio_tags(&track, &probe, &AudioTagOptions::default());
    assert_eq!(tags.name.as_deref(), Some("Probe title"));
    assert_eq!(tags.album.as_deref(), Some("Album"), "cut at the NUL");
    assert_eq!(
        (tags.index_number, tags.parent_index_number),
        (Some(4), Some(2))
    );
    assert_eq!(tags.production_year, Some(1999));
    assert_eq!(
        tags.premiere_date, None,
        "the year fallback is applied when merging"
    );
    assert_eq!(
        people(&tags),
        [
            ("A", PersonKind::Artist),
            ("B", PersonKind::Artist),
            ("C", PersonKind::Composer)
        ]
    );
    assert_eq!(tags.artists, ["A", "B"], "blank values dropped");
    assert_eq!(tags.album_artists, ["A", "B"], "falls back to the artists");
    assert_eq!(tags.genres, ["Rock", "Pop"]);
    assert_eq!(tags.normalization_gain, Some(-6.5));
}

#[test]
fn options_and_musicbrainz() {
    let track = AtlTrack {
        artist: Some("Fallback".to_owned()),
        album_artist: Some("AC/DC; Muse".to_owned()),
        additional: vec![
            field("ARTISTS", "X\u{1f}Y"),
            field("MusicBrainz Album Id", "a1/a2\u{1f}a3"),
            field("track.musicbrainz_artistid", "m1"),
            field("MUSICBRAINZ_RELEASEGROUPID", ""),
            field("MusicBrainz Release Group Id", "ignored"),
            field("UFID", "http://musicbrainz.org\0rec-1"),
        ],
        ..AtlTrack::default()
    };
    let options = AudioTagOptions {
        prefer_nonstandard_artists: true,
        custom_delimiters: Some(CustomDelimiters::new(
            &["/".to_owned(), ";".to_owned(), "ab".to_owned()],
            vec!["AC/DC".to_owned()],
        )),
    };
    let tags = metadata::read_audio_tags(&track, &EmbeddedMetadata::default(), &options);
    assert_eq!(tags.artists, ["X", "Y"], "ARTISTS preferred");
    assert_eq!(
        tags.album_artists,
        ["AC/DC", "Muse"],
        "whitelist kept whole"
    );
    let ids = &tags.provider_ids;
    assert_eq!(
        ids.get("MusicBrainzAlbum"),
        Some("a1"),
        "first value, then first part"
    );
    assert_eq!(
        ids.get("MusicBrainzArtist"),
        Some("m1"),
        "Matroska fallback key"
    );
    assert_eq!(
        ids.get("MusicBrainzReleaseGroup"),
        None,
        "an empty first name stops the search"
    );
    assert_eq!(
        ids.get("MusicBrainzRecording"),
        Some("rec-1"),
        "from the UFID"
    );
    assert_eq!(tags.premiere_date, None);
}
