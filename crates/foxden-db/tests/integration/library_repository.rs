//! `LibraryRepository`: libraries as rows (ADR 0014).

use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::Library;
use foxden_core::LibraryOptions;
use foxden_core::LibraryType;
use foxden_core::MediaPathInfo;
use foxden_core::PathCase;
use foxden_db::Database;
use foxden_db::RenameOutcome;
use sqlx::PgPool;

fn library(name: &str, library_type: Option<LibraryType>) -> Library {
    let path = format!("/config/root/default/{name}");
    let id = ItemId::from_key(
        ItemKind::CollectionFolder,
        &path,
        "/config",
        PathCase::Sensitive,
    )
    .expect("collection folders have an id");
    let mut options = LibraryOptions::default();
    options
        .path_infos
        .push(MediaPathInfo::new(&format!("/media/{name}")));
    Library {
        id,
        name: name.to_owned(),
        library_type,
        options,
    }
}

async fn database(pool: PgPool) -> Database {
    Database::from_pool(pool)
        .await
        .expect("migrations apply to the test database")
}

#[foxden_test_database::test]
async fn libraries_round_trip_and_list_by_name(pool: PgPool) {
    let db = database(pool).await;
    let libraries = db.libraries();
    let shows = library("Shows", Some(LibraryType::TvShows));
    let mut movies = library("Movies", Some(LibraryType::Movies));
    movies.options.enable_realtime_monitor = true;
    let mixed = library("anime", None);
    for each in [&shows, &movies, &mixed] {
        assert!(libraries.insert(each).await.unwrap(), "{} added", each.name);
    }
    assert_eq!(
        libraries.all().await.unwrap(),
        [movies.clone(), shows.clone(), mixed],
        "ordinal name order"
    );
    assert_eq!(
        libraries.get(movies.id).await.unwrap(),
        Some(movies.clone()),
        "by id"
    );
    assert_eq!(
        libraries.by_name("Shows").await.unwrap(),
        Some(shows),
        "by name"
    );
    assert_eq!(
        libraries.by_name("shows").await.unwrap(),
        None,
        "names are exact"
    );
    let mut same_name = library("Movies", None);
    same_name.id = ItemId::from_uuid(uuid::Uuid::from_u128(1));
    assert!(
        !libraries.insert(&same_name).await.unwrap(),
        "a taken name is refused"
    );
    assert!(
        !libraries.insert(&library("Movies", None)).await.unwrap(),
        "a taken id is refused"
    );
}

#[foxden_test_database::test]
async fn rename_keeps_the_id(pool: PgPool) {
    let db = database(pool).await;
    let libraries = db.libraries();
    let movies = library("Movies", Some(LibraryType::Movies));
    let shows = library("Shows", Some(LibraryType::TvShows));
    for each in [&movies, &shows] {
        libraries.insert(each).await.unwrap();
    }
    let rename = |id, name: &'static str| async move { libraries.rename(id, name).await.unwrap() };
    assert_eq!(
        rename(movies.id, "Films").await,
        RenameOutcome::Renamed,
        "renamed"
    );
    let stored = libraries.get(movies.id).await.unwrap().expect("same id");
    assert_eq!(stored.name, "Films", "new name");
    assert_eq!(
        rename(movies.id, "films").await,
        RenameOutcome::Renamed,
        "case"
    );
    assert_eq!(
        rename(movies.id, "Shows").await,
        RenameOutcome::NameTaken,
        "taken"
    );
    assert_eq!(
        rename(ItemId::from_uuid(uuid::Uuid::from_u128(9)), "X").await,
        RenameOutcome::NotFound,
        "missing"
    );
}

#[foxden_test_database::test]
async fn renames_to_one_name_at_once_take_it_once(pool: PgPool) {
    let db = database(pool).await;
    let libraries = db.libraries();
    for round in 0..20 {
        let first = library(&format!("A{round}"), None);
        let second = library(&format!("B{round}"), None);
        for each in [&first, &second] {
            libraries.insert(each).await.unwrap();
        }
        let name = format!("Same{round}");
        let (one, other) = tokio::join!(
            libraries.rename(first.id, &name),
            libraries.rename(second.id, &name),
        );
        let mut outcomes = [one.expect("no error"), other.expect("no error")];
        outcomes.sort_by_key(|outcome| *outcome == RenameOutcome::NameTaken);
        assert_eq!(
            outcomes,
            [RenameOutcome::Renamed, RenameOutcome::NameTaken],
            "round {round}"
        );
    }
}

#[foxden_test_database::test]
async fn options_update_and_delete(pool: PgPool) {
    let db = database(pool).await;
    let libraries = db.libraries();
    let mut music = library("Music", Some(LibraryType::Music));
    libraries.insert(&music).await.unwrap();
    music.options.prefer_nonstandard_artists_tag = true;
    music.options.path_infos.push(MediaPathInfo::new("/more"));
    assert!(
        libraries
            .update_options(music.id, &music.options)
            .await
            .unwrap(),
        "updated"
    );
    assert_eq!(
        libraries.get(music.id).await.unwrap(),
        Some(music.clone()),
        "stored"
    );
    assert!(libraries.delete(music.id).await.unwrap(), "deleted");
    assert!(!libraries.delete(music.id).await.unwrap(), "gone");
    assert!(
        !libraries
            .update_options(music.id, &music.options)
            .await
            .unwrap(),
        "nothing to update"
    );
}

#[foxden_test_database::test]
async fn partial_stored_options_take_defaults(pool: PgPool) {
    let db = database(pool.clone()).await;
    sqlx::query(
        "INSERT INTO libraries (id, name, options)
         VALUES ('00000000-0000-0000-0000-000000000001', 'Old', '{\"EnablePhotos\": false}')",
    )
    .execute(&pool)
    .await
    .unwrap();
    let stored = db
        .libraries()
        .by_name("Old")
        .await
        .unwrap()
        .expect("stored");
    let expected = LibraryOptions {
        enable_photos: false,
        ..LibraryOptions::default()
    };
    assert_eq!(stored.options, expected, "defaults for the rest");
    assert_eq!(stored.library_type, None, "no type");
}

#[foxden_test_database::test]
async fn lrclib_becomes_opt_in_for_stored_libraries(pool: PgPool) {
    let db = database(pool.clone()).await;
    sqlx::query(
        "INSERT INTO libraries (id, name, options) VALUES
         ('00000000-0000-0000-0000-000000000001', 'Empty', '{\"DisabledLyricFetchers\": []}'),
         ('00000000-0000-0000-0000-000000000002', 'Other', '{\"DisabledLyricFetchers\": [\"Other\"]}'),
         ('00000000-0000-0000-0000-000000000003', 'Already', '{\"DisabledLyricFetchers\": [\"LrcLib Lyrics\"]}'),
         ('00000000-0000-0000-0000-000000000004', 'Missing', '{}')",
    )
    .execute(&pool)
    .await
    .expect("inserted");
    // The migration, run on libraries stored before it.
    sqlx::raw_sql(include_str!("../../migrations/0038_lrclib_opt_in.sql"))
        .execute(&pool)
        .await
        .expect("the migration runs");
    let disabled = |name: &'static str| {
        let db = &db;
        async move {
            db.libraries()
                .by_name(name)
                .await
                .expect("reads")
                .expect("stored")
                .options
                .disabled_lyric_fetchers
        }
    };
    assert_eq!(disabled("Empty").await, ["LrcLib Lyrics"]);
    assert_eq!(disabled("Other").await, ["Other", "LrcLib Lyrics"]);
    assert_eq!(disabled("Already").await, ["LrcLib Lyrics"], "not twice");
    assert_eq!(disabled("Missing").await, ["LrcLib Lyrics"], "the default");
}
