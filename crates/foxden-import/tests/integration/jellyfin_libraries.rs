//! P18.2: the fixture's libraries (`root/default`) read with Jellyfin's
//! ids and media folders mapped.

use std::path::Path;

use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::LibraryType;
use foxden_core::PathCase;
use foxden_import::JellyfinLibraries;
use foxden_import::JellyfinSource;
use foxden_import::PathMapping;
use foxden_import::SourceOptions;

use crate::common;

fn source() -> JellyfinSource {
    JellyfinSource::open(&SourceOptions {
        program_data: common::program_data(),
        config_dir: None,
        mappings: vec![PathMapping {
            from: "/media".to_owned(),
            to: common::fixture().join("media"),
        }],
    })
    .expect("the fixture opens")
}

fn library_paths(libraries: &JellyfinLibraries, name: &str) -> Vec<String> {
    let library = libraries
        .libraries
        .iter()
        .find(|library| library.name == name)
        .expect("the library");
    library
        .options
        .path_infos
        .iter()
        .map(|info| info.path.clone())
        .collect()
}

#[test]
fn libraries_keep_their_ids_types_and_options() {
    let data_dir = Path::new("/srv/foxden");
    let libraries = JellyfinLibraries::read(&source(), data_dir).expect("reads");
    let names: Vec<&str> = libraries
        .libraries
        .iter()
        .map(|library| library.name.as_str())
        .collect();
    assert_eq!(names, ["Collections", "Movies", "Music", "Shows"]);
    let types: Vec<Option<LibraryType>> = libraries
        .libraries
        .iter()
        .map(|library| library.library_type)
        .collect();
    assert_eq!(
        types,
        [
            Some(LibraryType::BoxSets),
            Some(LibraryType::Movies),
            Some(LibraryType::Music),
            Some(LibraryType::TvShows),
        ]
    );
    for library in &libraries.libraries {
        let key = data_dir.join("root/default").join(&library.name);
        let ours = ItemId::from_key(
            ItemKind::CollectionFolder,
            &key.to_string_lossy(),
            "/srv/foxden",
            PathCase::Sensitive,
        );
        assert_eq!(
            Some(library.id),
            ours,
            "{}: Jellyfin's id is ours",
            library.name
        );
    }
    let movies = common::fixture().join("media/movies");
    assert_eq!(
        library_paths(&libraries, "Movies"),
        [movies.to_string_lossy()]
    );
    assert_eq!(
        library_paths(&libraries, "Collections"),
        ["/srv/foxden/data/collections"],
        "the collections folder is ours"
    );
    let movies_options = &libraries.libraries[1].options;
    assert!(
        !movies_options.enable_realtime_monitor,
        "the fixture's choice"
    );
    assert!(
        !movies_options.enable_trickplay_image_extraction,
        "the fixture's choice"
    );
}
