//! P18.1: `JellyfinSource` opens a real Jellyfin 10.11.11 program data
//! folder (the fixture), maps its stored paths, and refuses what it
//! cannot import.

use std::fs;
use std::path::Path;

use foxden_import::ImportError;
use foxden_import::JellyfinSource;
use foxden_import::PathMapping;
use foxden_import::SourceOptions;
use rusqlite::Connection;

use crate::common;

fn options(program_data: &Path) -> SourceOptions {
    SourceOptions {
        program_data: program_data.to_owned(),
        config_dir: None,
        mappings: vec![PathMapping {
            from: "/media".to_owned(),
            to: common::fixture().join("media"),
        }],
    }
}

fn unsupported(result: Result<JellyfinSource, ImportError>) -> String {
    match result {
        Err(ImportError::Unsupported(message)) => message,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[test]
fn the_fixture_opens_with_its_folders_and_counts() {
    let program_data = common::program_data();
    let source = JellyfinSource::open(&options(&program_data)).expect("the fixture opens");
    let folders = source.folders();
    assert_eq!(folders.config, program_data.join("config"));
    assert_eq!(folders.data, program_data.join("data"));
    assert_eq!(folders.metadata, program_data.join("metadata"));
    let report = source.report().expect("a report");
    assert_eq!(report.stored_program_data, "/config");
    assert_eq!(
        report.libraries,
        ["Collections", "Movies", "Music", "Shows"]
    );
    assert_eq!(report.rows("Users"), Some(2));
    assert_eq!(report.rows("ApiKeys"), Some(1));
    assert_eq!(
        report.rows("BaseItems"),
        Some(44),
        "without the placeholder"
    );
    assert_eq!(report.rows("UserData"), Some(15));
    let movies = report
        .item_kinds
        .iter()
        .find(|kind| kind.type_name == "MediaBrowser.Controller.Entities.Movies.Movie")
        .map(|kind| kind.items);
    assert_eq!(movies, Some(3));
    assert!(
        !report
            .item_kinds
            .iter()
            .any(|kind| kind.type_name == "PLACEHOLDER"),
        "{report}"
    );
    let text = report.to_string();
    assert!(text.contains("Movie"), "{text}");
}

#[test]
fn stored_paths_map_to_this_host() {
    let program_data = common::program_data();
    let source = JellyfinSource::open(&options(&program_data)).expect("the fixture opens");
    let paths = source.paths();
    assert_eq!(
        paths.map("/config/root/default"),
        program_data.join("root/default")
    );
    assert_eq!(
        paths.map("%AppDataPath%/playlists"),
        program_data.join("data/playlists")
    );
    assert_eq!(
        paths.map("%MetadataPath%/library/04/x/poster.png"),
        program_data.join("metadata/library/04/x/poster.png")
    );
    let movie = paths.map("/media/movies/Heat (1995)/Heat (1995).mkv");
    assert!(movie.is_file(), "{}", movie.display());
}

#[test]
fn the_source_is_not_written() {
    let temp = tempfile::tempdir().expect("temporary folder");
    let program_data = common::copy_program_data(temp.path());
    let database = program_data.join("data/jellyfin.db");
    let before = fs::read(&database).expect("read");
    let source = JellyfinSource::open(&options(&program_data)).expect("opens");
    source.report().expect("a report");
    drop(source);
    assert!(
        fs::read(&database).expect("read") == before,
        "the database is unchanged"
    );
    let names: Vec<String> = fs::read_dir(program_data.join("data"))
        .expect("read")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert!(
        !names.iter().any(|name| name.starts_with("jellyfin.db-")),
        "no journal beside it: {names:?}"
    );
}

#[test]
fn a_separate_metadata_folder_is_mapped() {
    let temp = tempfile::tempdir().expect("temporary folder");
    let program_data = common::copy_program_data(temp.path());
    let system = program_data.join("config/system.xml");
    let text = fs::read_to_string(&system).expect("read");
    fs::write(
        &system,
        text.replace(
            "<MetadataPath />",
            "<MetadataPath>/srv/metadata</MetadataPath>",
        ),
    )
    .expect("write");
    let mut options = options(&program_data);
    options.mappings.push(PathMapping {
        from: "/srv/metadata".to_owned(),
        to: temp.path().join("metadata"),
    });
    let source = JellyfinSource::open(&options).expect("opens");
    assert_eq!(source.folders().metadata, temp.path().join("metadata"));
    assert_eq!(
        source.paths().map("%MetadataPath%/People"),
        temp.path().join("metadata/People")
    );
}

#[test]
fn folders_without_a_migrated_database_are_refused() {
    let temp = tempfile::tempdir().expect("temporary folder");
    let message = unsupported(JellyfinSource::open(&options(temp.path())));
    assert!(
        message.contains("not a Jellyfin program data folder"),
        "{message}"
    );

    fs::create_dir_all(temp.path().join("data")).expect("create");
    fs::write(temp.path().join("data/library.db"), b"").expect("write");
    let message = unsupported(JellyfinSource::open(&options(temp.path())));
    assert!(message.contains("before 10.11"), "{message}");
}

/// The fixture with its migration history altered by `sql`.
fn with_history(sql: &str) -> String {
    let temp = tempfile::tempdir().expect("temporary folder");
    let program_data = common::copy_program_data(temp.path());
    let connection = Connection::open(program_data.join("data/jellyfin.db")).expect("open");
    connection.execute_batch(sql).expect("alter the history");
    drop(connection);
    unsupported(JellyfinSource::open(&options(&program_data)))
}

#[test]
fn a_database_of_the_development_line_opens() {
    let fixture = common::unstable_fixture();
    let source = JellyfinSource::open(&SourceOptions {
        program_data: fixture.join("program-data"),
        config_dir: None,
        mappings: vec![PathMapping {
            from: "/media".to_owned(),
            to: fixture.join("media"),
        }],
    })
    .expect("the development line's fixture opens");
    let report = source.report().expect("a report");
    assert_eq!(report.rows("Users"), Some(2));
    assert_eq!(
        report.libraries,
        ["Collections", "Movies", "Music", "Shows"]
    );
}

#[test]
fn unmigrated_and_newer_databases_are_refused() {
    let message = with_history(
        "DELETE FROM __EFMigrationsHistory WHERE MigrationId LIKE '%_MigrateLibraryDb';",
    );
    assert!(message.contains("MigrateLibraryDb"), "{message}");
    let message = with_history(
        "INSERT INTO __EFMigrationsHistory VALUES ('20270101000000_SomethingNew', '10.12.0');",
    );
    assert!(message.contains("SomethingNew"), "{message}");
}
