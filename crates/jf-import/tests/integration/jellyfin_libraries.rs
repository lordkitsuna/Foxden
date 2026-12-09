//! P18.2: the fixture's libraries (`root/default`) read with Jellyfin's
//! ids and media folders mapped, and stored as rows.

use std::path::Path;

use jf_core::ItemId;
use jf_core::ItemKind;
use jf_core::LibraryType;
use jf_core::PathCase;
use jf_db::Database;
use jf_import::ImportError;
use jf_import::JellyfinLibraries;
use jf_import::JellyfinSource;
use jf_import::PathMapping;
use jf_import::SourceOptions;
use sqlx::PgPool;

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
    let data_dir = Path::new("/srv/jellyfin-rs");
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
            "/srv/jellyfin-rs",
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
        ["/srv/jellyfin-rs/data/collections"],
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

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn libraries_are_stored_once(pool: PgPool) {
    let database = Database::from_pool(pool).await.expect("migrates");
    let libraries =
        JellyfinLibraries::read(&source(), Path::new("/srv/jellyfin-rs")).expect("reads");
    libraries.import(&database).await.expect("imports");
    let stored = database.libraries().all().await.expect("reads back");
    assert_eq!(stored.len(), 4);
    for library in &libraries.libraries {
        let row = database
            .libraries()
            .get(library.id)
            .await
            .expect("reads")
            .expect("stored under Jellyfin's id");
        assert_eq!(&row, library);
    }
    match libraries.import(&database).await {
        Err(ImportError::Unsupported(message)) => {
            assert!(message.contains("libraries already"), "{message}");
        }
        other => panic!("a second import is refused, got {other:?}"),
    }
}
