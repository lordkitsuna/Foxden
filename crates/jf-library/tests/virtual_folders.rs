//! `VirtualFolders`: Jellyfin's library rules on the `libraries` table.

use std::path::Path;

use jf_core::ItemId;
use jf_core::ItemKind;
use jf_core::LibraryOptions;
use jf_core::LibraryType;
use jf_core::MediaPathInfo;
use jf_core::PathCase;
use jf_db::Database;
use jf_db::RenameOutcome;
use jf_library::LibraryError;
use jf_library::VirtualFolders;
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

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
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

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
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

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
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

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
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
        jf_library::valid_file_name("a/b\\c:d*e?f\u{1}g\u{7f}"),
        "a b c d e f g\u{7f}",
        "DEL stays"
    );
}
