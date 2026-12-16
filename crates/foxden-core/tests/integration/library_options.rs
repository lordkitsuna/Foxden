//! `LibraryOptions`: Jellyfin's defaults and property names.

use foxden_core::EmbeddedSubtitleOptions;
use foxden_core::ImageType;
use foxden_core::ItemId;
use foxden_core::Library;
use foxden_core::LibraryOptions;
use foxden_core::MediaPathInfo;
use foxden_core::TypeOptions;
use serde_json::json;
use uuid::Uuid;

#[test]
fn missing_properties_take_the_constructor_defaults() {
    let options: LibraryOptions =
        serde_json::from_value(json!({"EnableRealtimeMonitor": true})).unwrap();
    let expected = LibraryOptions {
        enable_realtime_monitor: true,
        ..LibraryOptions::default()
    };
    assert_eq!(options, expected, "only the given property changes");
    assert!(
        expected.enabled && expected.enable_photos,
        "enabled, photos"
    );
    assert!(
        expected.enable_automatic_series_grouping
            && expected.skip_subtitles_if_audio_track_matches
            && expected.require_perfect_subtitle_match
            && expected.save_subtitles_with_media,
        "the other switches the constructor turns on"
    );
    assert_eq!(expected.season_zero_display_name, "Specials", "season zero");
    assert_eq!(
        expected.custom_tag_delimiters,
        ["/", "|", ";", "\\"],
        "default delimiters"
    );
    assert_eq!(
        expected.allow_embedded_subtitles,
        EmbeddedSubtitleOptions::AllowAll,
        "embedded subtitles"
    );
}

#[test]
fn properties_use_jellyfins_names() {
    let mut options = LibraryOptions::default();
    options.path_infos.push(MediaPathInfo::new("/media/movies"));
    options.type_options.push(TypeOptions {
        item_type: "Movie".to_owned(),
        ..TypeOptions::default()
    });
    let value = serde_json::to_value(&options).unwrap();
    assert_eq!(value["EnableLUFSScan"], json!(false), "LUFS spelling");
    assert_eq!(
        value["PathInfos"],
        json!([{"Path": "/media/movies"}]),
        "paths"
    );
    assert_eq!(value["TypeOptions"][0]["Type"], json!("Movie"), "type");
    assert_eq!(
        value["AllowEmbeddedSubtitles"],
        json!("AllowAll"),
        "enum name"
    );
    let back: LibraryOptions = serde_json::from_value(value).unwrap();
    assert_eq!(back, options, "round trip");
}

#[test]
fn image_options_default_to_one_primary_image() {
    let options: TypeOptions =
        serde_json::from_value(json!({"Type": "Series", "ImageOptions": [{"MinWidth": 1280}]}))
            .unwrap();
    let image = &options.image_options[0];
    assert_eq!(image.image_type, ImageType::Primary, "type");
    assert_eq!(image.limit, 1, "limit");
    assert_eq!(image.min_width, 1280, "width");
    assert!(
        serde_json::from_value::<TypeOptions>(json!({"ImageOptions": [{"Type": "Poster"}]}))
            .is_err(),
        "unknown image types are errors"
    );
}

#[test]
fn type_options_match_ignoring_case() {
    let mut options = LibraryOptions::default();
    options.type_options.push(TypeOptions {
        item_type: "Series".to_owned(),
        ..TypeOptions::default()
    });
    assert!(options.type_options("series").is_some(), "case ignored");
    assert!(options.type_options("Season").is_none(), "other types");
}

#[test]
fn locations_are_the_sorted_paths() {
    let mut options = LibraryOptions::default();
    for path in ["/b", "/a/z", "/a"] {
        options.path_infos.push(MediaPathInfo::new(path));
    }
    let library = Library {
        id: ItemId::from_uuid(Uuid::nil()),
        name: "Movies".to_owned(),
        library_type: None,
        options,
    };
    assert_eq!(library.locations(), ["/a", "/a/z", "/b"], "sorted");
}
