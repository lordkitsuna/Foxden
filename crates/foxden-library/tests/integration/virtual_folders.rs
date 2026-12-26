//! `VirtualFolders`: Jellyfin's library rules on the `libraries` table.

use std::path::Path;
use std::path::PathBuf;

use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::LibraryOptions;
use foxden_core::LibraryType;
use foxden_core::MediaPathInfo;
use foxden_core::PathCase;
use foxden_db::Database;
use foxden_db::RenameOutcome;
use foxden_library::LibraryError;
use foxden_library::VirtualFolders;
use sqlx::PgPool;
use tempfile::TempDir;

const DATA_DIR: &str = "/var/lib/jellyfin";

struct Fixture {
    database: Database,
    media: TempDir,
}

impl Fixture {
    async fn new(pool: PgPool) -> Self {
        Self {
            database: Database::from_pool(pool)
                .await
                .expect("migrations apply to the test database"),
            media: tempfile::tempdir().expect("a temporary media folder"),
        }
    }

    fn folders(&self) -> VirtualFolders<'_> {
        VirtualFolders::new(&self.database, Path::new(DATA_DIR), PathCase::Sensitive)
    }

    /// A media folder that exists.
    fn folder(&self, name: &str) -> MediaPathInfo {
        let path = self.media.path().join(name);
        std::fs::create_dir_all(&path).expect("creates the media folder");
        MediaPathInfo::new(&path.to_string_lossy())
    }

    fn options(&self, folders: &[&str]) -> LibraryOptions {
        LibraryOptions {
            path_infos: folders.iter().map(|name| self.folder(name)).collect(),
            ..LibraryOptions::default()
        }
    }
}

#[foxden_test_database::test]
async fn added_libraries_get_clean_numbered_names(pool: PgPool) {
    let fixture = Fixture::new(pool).await;
    let folders = fixture.folders();
    let movies = folders
        .add(
            " Movies ",
            Some(LibraryType::Movies),
            fixture.options(&["m"]),
        )
        .await
        .unwrap();
    assert_eq!(movies.name, "Movies", "trimmed");
    let expected_id = ItemId::from_key(
        ItemKind::CollectionFolder,
        "/var/lib/jellyfin/root/default/Movies",
        DATA_DIR,
        PathCase::Sensitive,
    );
    assert_eq!(
        Some(movies.id),
        expected_id,
        "Jellyfin's collection folder id"
    );
    let second = folders
        .add("Movies", None, LibraryOptions::default())
        .await
        .unwrap();
    let third = folders
        .add("Movies", None, LibraryOptions::default())
        .await
        .unwrap();
    assert_eq!(
        (second.name.as_str(), third.name.as_str()),
        ("Movies2", "Movies3"),
        "numbered"
    );
    let odd = folders
        .add("TV: \"Shows\"", None, LibraryOptions::default())
        .await
        .unwrap();
    assert_eq!(odd.name, "TV   Shows ", "invalid characters become spaces");
    let names: Vec<String> = folders
        .list()
        .await
        .unwrap()
        .into_iter()
        .map(|library| library.name)
        .collect();
    assert_eq!(
        names,
        ["Movies", "Movies2", "Movies3", "TV   Shows "],
        "listed"
    );
}

#[foxden_test_database::test]
async fn adding_checks_names_and_folders(pool: PgPool) {
    let fixture = Fixture::new(pool).await;
    let folders = fixture.folders();
    let blank = folders.add("  ", None, LibraryOptions::default()).await;
    assert!(
        matches!(blank, Err(LibraryError::InvalidArgument(_))),
        "{blank:?}"
    );
    let mut options = LibraryOptions::default();
    options
        .path_infos
        .push(MediaPathInfo::new("/does/not/exist"));
    let missing = folders.add("Movies", None, options).await;
    assert!(
        matches!(missing, Err(LibraryError::InvalidArgument(_))),
        "{missing:?}"
    );
    assert!(folders.list().await.unwrap().is_empty(), "nothing added");
}

#[foxden_test_database::test]
async fn rename_and_remove(pool: PgPool) {
    let fixture = Fixture::new(pool).await;
    let folders = fixture.folders();
    let movies = folders
        .add("Movies", None, LibraryOptions::default())
        .await
        .unwrap();
    folders
        .add("Shows", None, LibraryOptions::default())
        .await
        .unwrap();
    assert_eq!(
        folders.rename("Movies", "Films").await.unwrap(),
        RenameOutcome::Renamed,
        "renamed"
    );
    assert_eq!(folders.list().await.unwrap()[0].id, movies.id, "same id");
    assert_eq!(
        folders.rename("Films", "Shows").await.unwrap(),
        RenameOutcome::NameTaken,
        "taken"
    );
    assert_eq!(
        folders.rename("Nope", "X").await.unwrap(),
        RenameOutcome::NotFound,
        "missing"
    );
    assert!(
        matches!(
            folders.rename("Films", " ").await,
            Err(LibraryError::InvalidArgument(_))
        ),
        "blank new name"
    );
    folders.remove("Films").await.unwrap();
    let again = folders.remove("Films").await;
    assert!(matches!(again, Err(LibraryError::NotFound(_))), "{again:?}");
}

#[foxden_test_database::test]
async fn media_paths(pool: PgPool) {
    let fixture = Fixture::new(pool).await;
    let folders = fixture.folders();
    let music = folders
        .add("Music", None, fixture.options(&["a"]))
        .await
        .unwrap();
    let added = fixture.folder("b");
    folders.add_path("Music", added.clone()).await.unwrap();
    let missing = folders
        .add_path("Music", MediaPathInfo::new("/does/not/exist"))
        .await;
    assert!(
        matches!(missing, Err(LibraryError::NotFound(_))),
        "{missing:?}"
    );
    let no_library = folders.add_path("Nope", fixture.folder("c")).await;
    assert!(
        matches!(no_library, Err(LibraryError::NotFound(_))),
        "{no_library:?}"
    );
    folders
        .remove_path("Music", &music.options.path_infos[0].path)
        .await
        .unwrap();
    let stored = folders.list().await.unwrap().remove(0);
    assert_eq!(
        stored.options.path_infos,
        std::slice::from_ref(&added),
        "one folder left"
    );

    // Options updates replace the options but keep left-out folders.
    let mut options = fixture.options(&["d"]);
    options.enable_realtime_monitor = true;
    assert!(
        folders
            .update_options(music.id, options.clone())
            .await
            .unwrap(),
        "updated"
    );
    let stored = folders.list().await.unwrap().remove(0);
    options.path_infos.push(added);
    assert_eq!(stored.options, options, "new options, old folder kept");
    let unknown = ItemId::from_uuid(uuid::Uuid::from_u128(5));
    assert!(
        !folders.update_options(unknown, options).await.unwrap(),
        "no such library"
    );
}

#[test]
fn file_names_lose_invalid_characters() {
    assert_eq!(
        foxden_library::valid_file_name("a/b\\c:d*e?f\u{1}g\u{7f}"),
        "a b c d e f g\u{7f}",
        "DEL stays"
    );
}

/// A media folder must be absolute and apart from the server's folders,
/// when added with a library, to one, or through its options (ADR 0070).
#[foxden_test_database::test]
async fn media_folders_stay_apart_from_the_servers(pool: PgPool) {
    let fixture = Fixture::new(pool).await;
    let cache = fixture.folder("cache");
    let own = [PathBuf::from(&cache.path)];
    let folders = fixture.folders().with_server_folders(&own);
    let refused =
        |result: Result<(), LibraryError>| matches!(result, Err(LibraryError::InvalidArgument(_)));
    let music = folders
        .add("Music", None, fixture.options(&["music"]))
        .await
        .unwrap();
    let inside = fixture.folder("cache/music");
    let holding = MediaPathInfo::new(&fixture.media.path().to_string_lossy());
    for path in [inside, holding, MediaPathInfo::new("relative/music")] {
        let options = LibraryOptions {
            path_infos: vec![path.clone()],
            ..LibraryOptions::default()
        };
        let added = folders.add("Films", None, options.clone()).await;
        assert!(
            refused(added.map(|_| ())),
            "{} for a new library",
            path.path
        );
        let added = folders.add_path("Music", path.clone()).await;
        assert!(refused(added), "{} added to a library", path.path);
        let updated = folders.update_options(music.id, options).await;
        assert!(refused(updated.map(|_| ())), "{} in the options", path.path);
    }
    let in_data = folders
        .add_path("Music", MediaPathInfo::new(&format!("{DATA_DIR}/metadata")))
        .await;
    assert!(refused(in_data), "in the data folder");
    folders
        .add_path("Music", fixture.folder("more-music"))
        .await
        .unwrap();
}
