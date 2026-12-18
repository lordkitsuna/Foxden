//! Precedence of local metadata over an item's values during a library
//! scan, and of embedded audio tags (P6.6).

use chrono::TimeZone;
use chrono::Utc;
use foxden_core::MetadataField;
use foxden_core::Person;
use foxden_core::PersonKind;
use foxden_library::metadata;
use foxden_library::metadata::AudioTags;
use foxden_library::metadata::ItemMetadata;
use foxden_library::metadata::MediaKind;
use foxden_library::metadata::NfoPerson;
use foxden_library::metadata::Refresh;

/// An item as the scanner and probe left it.
fn item() -> ItemMetadata {
    let mut item = ItemMetadata::default();
    item.names.name = Some("File Name".to_owned());
    item.overview = Some("Old overview".to_owned());
    item.numbers.parent_index = Some(1);
    item.run_time_ticks = Some(42);
    item.lists.studios = vec!["Old Studio".to_owned()];
    item.provider_ids.set("Tvdb", "1");
    item.provider_ids.set("Imdb", "tt1");
    item
}

/// An NFO with the fields the cases need.
fn nfo() -> ItemMetadata {
    let mut nfo = ItemMetadata::default();
    nfo.names.name = Some("NFO Title".to_owned());
    nfo.numbers.parent_index = Some(2);
    nfo.run_time_ticks = Some(99);
    nfo.lists.genres = vec!["Drama".to_owned()];
    nfo.provider_ids.set("Tvdb", "2");
    nfo.dates.date_added = Some(
        Utc.with_ymd_and_hms(2020, 1, 2, 3, 4, 5)
            .single()
            .expect("date"),
    );
    nfo
}

struct Case {
    name: &'static str,
    prepare: fn(&mut ItemMetadata, &mut ItemMetadata),
    /// Whether the result is as expected.
    check: fn(&ItemMetadata) -> bool,
}

const CASES: &[Case] = &[
    Case {
        name: "the NFO name replaces the file name",
        prepare: |_, _| {},
        check: |result| result.names.name.as_deref() == Some("NFO Title"),
    },
    Case {
        name: "a locked name stays",
        prepare: |item, _| item.settings.locked_fields.push(MetadataField::Name),
        check: |result| result.names.name.as_deref() == Some("File Name"),
    },
    Case {
        name: "a blank NFO name never replaces",
        prepare: |_, nfo| nfo.names.name = Some("  ".to_owned()),
        check: |result| result.names.name.as_deref() == Some("File Name"),
    },
    Case {
        name: "fields the NFO lacks are kept",
        prepare: |_, _| {},
        check: |result| {
            result.overview.as_deref() == Some("Old overview")
                && result.lists.studios == ["Old Studio"]
        },
    },
    Case {
        name: "a locked overview stays even when the NFO has one",
        prepare: |item, nfo| {
            item.settings.locked_fields.push(MetadataField::Overview);
            nfo.overview = Some("New".to_owned());
        },
        check: |result| result.overview.as_deref() == Some("Old overview"),
    },
    Case {
        name: "NFO genres are taken",
        prepare: |_, _| {},
        check: |result| result.lists.genres == ["Drama"],
    },
    Case {
        name: "locked genres stay empty",
        prepare: |item, _| item.settings.locked_fields.push(MetadataField::Genres),
        check: |result| result.lists.genres.is_empty(),
    },
    Case {
        name: "provider ids: NFO wins per provider, others kept",
        prepare: |_, _| {},
        check: |result| {
            result.provider_ids.get("Tvdb") == Some("2")
                && result.provider_ids.get("Imdb") == Some("tt1")
        },
    },
    Case {
        name: "the probe's runtime wins for audio and video",
        prepare: |_, _| {},
        check: |result| result.run_time_ticks == Some(42),
    },
    Case {
        name: "the NFO's season number wins over the path's (docs/architecture.md section 1)",
        prepare: |_, _| {},
        check: |result| result.numbers.parent_index == Some(2),
    },
    Case {
        name: "without an NFO season the path's stays",
        prepare: |_, nfo| nfo.numbers.parent_index = None,
        check: |result| result.numbers.parent_index == Some(1),
    },
    Case {
        name: "dateadded becomes the creation date",
        prepare: |_, _| {},
        check: |result| result.dates.date_added.is_some(),
    },
    Case {
        name: "NFO locks are adopted",
        prepare: |_, nfo| {
            nfo.settings.is_locked = true;
            nfo.settings.locked_fields = vec![MetadataField::Cast];
        },
        check: |result| {
            result.settings.is_locked && result.settings.locked_fields == [MetadataField::Cast]
        },
    },
    Case {
        name: "a locked item is left alone",
        prepare: |item, _| item.settings.is_locked = true,
        check: |result| result.names.name.as_deref() == Some("File Name"),
    },
    Case {
        name: "an empty NFO sort title keeps the item's",
        prepare: |item, nfo| {
            item.names.forced_sort_name = Some("Kept".to_owned());
            nfo.names.forced_sort_name = Some(String::new());
        },
        check: |result| result.names.forced_sort_name.as_deref() == Some("Kept"),
    },
];

#[test]
fn scan_precedence_table() {
    for case in CASES {
        let (mut item, mut nfo) = (item(), nfo());
        (case.prepare)(&mut item, &mut nfo);
        metadata::apply_local_metadata(&mut item, Some(&nfo), MediaKind::AudioOrVideo);
        assert!((case.check)(&item), "{}: {item:?}", case.name);
    }
}

#[test]
fn without_local_metadata_nothing_changes() {
    let mut scanned = item();
    metadata::apply_local_metadata(&mut scanned, None, MediaKind::Other);
    assert_eq!(scanned, item());
}

#[test]
fn folders_take_the_nfo_runtime() {
    let mut series = item();
    metadata::apply_local_metadata(&mut series, Some(&nfo()), MediaKind::Other);
    assert_eq!(series.run_time_ticks, Some(99));
}

#[test]
fn audio_tags_precedence() {
    let tags = AudioTags {
        name: Some("Tag Title".to_owned()),
        album: Some("Tag Album".to_owned()),
        index_number: Some(3),
        production_year: Some(1999),
        genres: vec!["Rock".to_owned()],
        people: vec![Person::new("Ann".to_owned(), PersonKind::Artist)],
        artists: vec!["Ann".to_owned()],
        album_artists: vec!["Ann".to_owned()],
        ..AudioTags::default()
    };
    let mut song = item();
    song.kind_fields.album = Some("Existing Album".to_owned());
    song.lists.genres = vec!["Jazz".to_owned()];
    song.people = vec![NfoPerson {
        person: Person::new("Old".to_owned(), PersonKind::Artist),
        sort_order: None,
        image_url: None,
    }];
    let mut scanned = song.clone();
    metadata::apply_audio_tags(&mut scanned, &tags, Refresh::Scan);
    assert_eq!(
        scanned.names.name.as_deref(),
        Some("Tag Title"),
        "the name is always taken"
    );
    assert_eq!(
        scanned.kind_fields.album.as_deref(),
        Some("Existing Album"),
        "a scan only fills"
    );
    assert_eq!(
        scanned.lists.genres,
        ["Jazz"],
        "genres only when the item has none"
    );
    assert_eq!(scanned.people[0].person.name, "Ann", "people are replaced");
    assert_eq!(
        scanned
            .dates
            .premiere_date
            .map(|date| date.to_rfc3339())
            .as_deref(),
        Some("1999-01-01T00:00:00+00:00"),
        "January 1 of the year without a tag date"
    );
    let mut replaced = song.clone();
    metadata::apply_audio_tags(&mut replaced, &tags, Refresh::ReplaceAll);
    assert_eq!(replaced.kind_fields.album.as_deref(), Some("Tag Album"));
    assert_eq!(replaced.lists.genres, ["Rock"]);
    let mut locked = song;
    locked.settings.locked_fields = vec![MetadataField::Name, MetadataField::Cast];
    metadata::apply_audio_tags(&mut locked, &tags, Refresh::Scan);
    assert_eq!(
        locked.names.name.as_deref(),
        Some("File Name"),
        "locked name"
    );
    assert_eq!(locked.people[0].person.name, "Old", "locked cast");
}
