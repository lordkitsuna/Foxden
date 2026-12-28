//! P18.4a: the fixture's items imported, shaped as a scan here makes
//! them, with their links, values, people, locked fields and keys.

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::path::Path;
use std::path::PathBuf;

use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::MetadataField;
use foxden_core::PathCase;
use foxden_core::PersonKind;
use foxden_db::Database;
use foxden_db::ItemQuery;
use foxden_import::ImportTarget;
use foxden_import::JellyfinImport;
use foxden_import::JellyfinSource;
use foxden_import::PathMapping;
use foxden_import::SourceOptions;
use rusqlite::Connection;
use sqlx::PgPool;
use uuid::Uuid;
use uuid::uuid;

use crate::common;

const MOVIES: Uuid = uuid!("F137A2DD-21BB-C1B9-9AA5-C0F6BF02A805");
const HEAT: Uuid = uuid!("E1245117-2622-A2DD-E24D-629C942B1433");
const BIG_BUCK_BUNNY: Uuid = uuid!("4216013F-9573-0304-F9D9-979A8C67A36F");
const SERIES: Uuid = uuid!("6F3B840F-1351-6D47-A058-1815D69A855A");
const SEASON_1: Uuid = uuid!("C9A59F98-6867-C58E-AE2F-0DBA8FFB712F");
const EPISODE_1: Uuid = uuid!("10831EE4-3B88-4ED1-0308-EB2417A278F1");
const COLLECTION: Uuid = uuid!("8B361508-0685-5DE0-2C3E-CD6269FD275B");

fn source() -> JellyfinSource {
    source_at(common::program_data())
}

fn source_at(program_data: PathBuf) -> JellyfinSource {
    JellyfinSource::open(&SourceOptions {
        program_data,
        config_dir: None,
        mappings: vec![PathMapping {
            from: "/media".to_owned(),
            to: common::fixture().join("media"),
        }],
    })
    .expect("the fixture opens")
}

/// The fixture imported into `database`, with `folder` as this server's
/// program data folder.
async fn import(database: &Database, folder: &Path) -> JellyfinImport {
    let config_dir = folder.join("config");
    let target = ImportTarget {
        data_dir: folder,
        config_dir: &config_dir,
        trickplay_dir: &foxden_core::TrickplayStore::default_root(
            &foxden_core::ServerPaths::internal_data_dir_of(folder),
        ),
    };
    let import = JellyfinImport::read(&source(), &target).expect("reads");
    assert!(import.notes().is_empty(), "{:?}", import.notes());
    import.write(database).await.expect("writes");
    import
}

async fn item(database: &Database, import: &JellyfinImport, id: Uuid) -> Item {
    database
        .items()
        .get(common::ours(import, id))
        .await
        .expect("reads")
        .expect("imported")
}

#[foxden_test_database::test]
async fn items_hang_under_their_library(pool: PgPool) {
    let database = Database::from_pool(pool).await.expect("migrates");
    let folder = tempfile::tempdir().expect("a folder");
    let import = import(&database, folder.path()).await;
    let page = database
        .items()
        .query(&ItemQuery::default())
        .await
        .expect("queries");
    let mut kinds: BTreeMap<ItemKind, usize> = BTreeMap::new();
    for item in &page.items {
        *kinds.entry(item.kind).or_default() += 1;
    }
    assert_eq!(
        kinds.get(&ItemKind::Folder),
        None,
        "media folders are left out"
    );
    assert_eq!(
        kinds.get(&ItemKind::UserView),
        None,
        "views are made on request"
    );
    assert_eq!(kinds.get(&ItemKind::Movie), Some(&3));
    assert_eq!(kinds.get(&ItemKind::Episode), Some(&3));
    let heat = item(&database, &import, HEAT).await;
    let movies = common::ours(&import, MOVIES);
    assert_eq!(heat.links.parent_id, Some(movies));
    assert_eq!(heat.links.top_parent_id, Some(movies));
    let ancestors = database.items().ancestors(heat.id).await.expect("reads");
    assert_eq!(ancestors.first(), Some(&movies));
    assert_eq!(ancestors.len(), 3, "library, user root, root");
    let expected = common::fixture().join("media/movies/Heat (1995)/Heat (1995).mkv");
    assert_eq!(
        heat.path.as_deref().map(Path::new),
        Some(expected.as_path())
    );
    let library = item(&database, &import, MOVIES).await;
    assert_eq!(library.links.top_parent_id, Some(movies));
    let expected = folder.path().join("root/default/Movies");
    assert_eq!(
        library.path.as_deref().map(Path::new),
        Some(expected.as_path()),
        "Jellyfin's own folders become ours"
    );
}

#[foxden_test_database::test]
async fn metadata_edits_and_locks_are_kept(pool: PgPool) {
    let database = Database::from_pool(pool).await.expect("migrates");
    let folder = tempfile::tempdir().expect("a folder");
    let import = import(&database, folder.path()).await;
    let bunny = item(&database, &import, BIG_BUCK_BUNNY).await;
    assert_eq!(
        bunny.metadata.locked_fields,
        [MetadataField::Genres, MetadataField::Overview]
    );
    assert_eq!(bunny.values.tags, ["edited"]);
    assert_eq!(bunny.values.genres, ["Animation", "Comedy", "Fixture"]);
    assert_eq!(bunny.provider_ids.get("Imdb"), Some("tt1254207"));
    let heat = item(&database, &import, HEAT).await;
    let people: Vec<(&str, PersonKind, Option<&str>)> = heat
        .people
        .iter()
        .map(|person| (person.name.as_str(), person.kind, person.role.as_deref()))
        .collect();
    assert_eq!(
        people,
        [
            ("Fixture Actor", PersonKind::Actor, Some("Lead")),
            ("Fixture Director", PersonKind::Director, None),
        ]
    );
}

#[foxden_test_database::test]
async fn episodes_link_to_their_series_and_season(pool: PgPool) {
    let database = Database::from_pool(pool).await.expect("migrates");
    let folder = tempfile::tempdir().expect("a folder");
    let import = import(&database, folder.path()).await;
    let episode = item(&database, &import, EPISODE_1).await;
    assert_eq!(episode.links.series_id, Some(common::ours(&import, SERIES)));
    assert_eq!(
        episode.links.season_id,
        Some(common::ours(&import, SEASON_1))
    );
    assert_eq!(
        episode.links.parent_id,
        Some(common::ours(&import, SEASON_1))
    );
    assert_eq!(episode.index_number, Some(1));
    assert!(episode.file.is_some(), "a file's facts");
    let series = item(&database, &import, SERIES).await;
    let status = series.series.as_ref().and_then(|series| series.status);
    assert_eq!(status.map(|status| status.as_str()), Some("Continuing"));
}

/// Jellyfin writes user data under every key of an item; ours is one of
/// them, so played state and positions carry over (P18.5).
#[test]
fn user_data_keys_are_jellyfins() {
    let source = source();
    let mut statement = source
        .connection()
        .prepare("SELECT ItemId, CustomDataKey FROM UserData")
        .expect("prepares");
    struct Key {
        item_id: String,
        key: String,
    }
    let keys: Vec<Key> = statement
        .query_map([], |row| {
            Ok(Key {
                item_id: row.get(0)?,
                key: row.get(1)?,
            })
        })
        .expect("queries")
        .map(|row| row.expect("a row"))
        .collect();
    let mut by_item: BTreeMap<Uuid, BTreeSet<String>> = BTreeMap::new();
    for key in keys {
        let id = Uuid::parse_str(&key.item_id).expect("a GUID");
        by_item.entry(id).or_default().insert(key.key);
    }
    let folder = tempfile::tempdir().expect("a folder");
    let config_dir = folder.path().join("config");
    let target = ImportTarget {
        data_dir: Path::new("/srv/foxden"),
        config_dir: &config_dir,
        trickplay_dir: &foxden_core::TrickplayStore::default_root(
            &foxden_core::ServerPaths::internal_data_dir_of(Path::new("/srv/foxden")),
        ),
    };
    let import = JellyfinImport::read(&source, &target).expect("reads");
    assert!(by_item.len() >= 6, "the fixture has user data");
    for (id, keys) in &by_item {
        let ours = common::ours(&import, *id);
        let item = import
            .items()
            .iter()
            .find(|item| item.id == ours)
            .expect("the item is imported");
        // An item keyed by its id, whose media folder moved, has a new
        // key with its new id (its user data follows, P18.5).
        let new_id_key = ours.as_uuid().to_string();
        assert!(
            keys.contains(&item.user_data_key) || item.user_data_key == new_id_key,
            "{}: {:?} is one of {keys:?}",
            item.names.name,
            item.user_data_key
        );
    }
}

/// Media whose folder moved (`/media` here is elsewhere) takes the ids a
/// scan gives it, with its links, keys and user data following; items in
/// Jellyfin's own folders keep their ids, which are relative to it.
#[foxden_test_database::test]
async fn moved_media_takes_the_ids_a_scan_gives(pool: PgPool) {
    let database = Database::from_pool(pool).await.expect("migrates");
    let folder = tempfile::tempdir().expect("a folder");
    let import = import(&database, folder.path()).await;
    let data_dir = folder.path().to_string_lossy();
    let heat = item(&database, &import, HEAT).await;
    let path = heat.path.as_deref().expect("a path");
    let scanned = ItemId::from_key(ItemKind::Movie, path, &data_dir, PathCase::Sensitive);
    assert_eq!(Some(heat.id), scanned);
    assert_ne!(heat.id.as_uuid(), HEAT, "a new id");
    assert_eq!(
        heat.presentation_unique_key.as_deref(),
        Some(heat.id.as_uuid().simple().to_string().as_str()),
        "the key made from the id follows it"
    );
    let episode = item(&database, &import, EPISODE_1).await;
    let series = common::ours(&import, SERIES);
    assert_eq!(episode.links.series_id, Some(series));
    assert_eq!(
        common::ours(&import, MOVIES).as_uuid(),
        MOVIES,
        "libraries keep theirs"
    );
    let moved = import.moved_ids();
    assert_eq!(moved.get(&ItemId::from_uuid(HEAT)), Some(&heat.id));
    assert!(!moved.contains_key(&ItemId::from_uuid(MOVIES)));
}

#[test]
fn books_and_photos_are_left_out() {
    let installation = tempfile::tempdir().expect("a folder");
    let program_data = common::copy_program_data(installation.path());
    let connection = Connection::open(program_data.join("data/jellyfin.db")).expect("opens");
    // An album in the movies' media folder holding a photo and Big Buck
    // Bunny (Jellyfin's home videos keep videos in albums), and a book.
    let media_folder = "BA9C5CAD-4CCD-8753-66BF-54FD50E04928";
    let album = "0A1B0000-0000-0000-0000-000000000001";
    let rows = [
        (album, "PhotoAlbum", media_folder, 1),
        ("0A1B0000-0000-0000-0000-000000000002", "Photo", album, 0),
        (
            "0A1B0000-0000-0000-0000-000000000003",
            "Book",
            media_folder,
            0,
        ),
    ];
    for (id, kind, parent, is_folder) in rows {
        connection
            .execute(
                "INSERT INTO BaseItems (Id, Type, ParentId, TopParentId, IsFolder, IsInMixedFolder,
                                        IsLocked, IsMovie, IsRepeat, IsSeries, IsVirtualItem)
                 VALUES (?1, ?2, ?3, ?4, ?5, 0, 0, 0, 0, 0, 0)",
                (
                    id,
                    format!("MediaBrowser.Controller.Entities.{kind}"),
                    parent,
                    media_folder,
                    is_folder,
                ),
            )
            .expect("adds an item");
    }
    connection
        .execute(
            "UPDATE BaseItems SET ParentId = ?1 WHERE Id = ?2",
            [album, &BIG_BUCK_BUNNY.to_string().to_uppercase()],
        )
        .expect("moves a movie into the album");
    drop(connection);
    let folder = tempfile::tempdir().expect("a folder");
    let config_dir = folder.path().join("config");
    let target = ImportTarget {
        data_dir: folder.path(),
        config_dir: &config_dir,
        trickplay_dir: &foxden_core::TrickplayStore::default_root(
            &foxden_core::ServerPaths::internal_data_dir_of(folder.path()),
        ),
    };
    let import = JellyfinImport::read(&source_at(program_data), &target).expect("reads");
    let left_out = [ItemKind::Book, ItemKind::Photo, ItemKind::PhotoAlbum];
    assert!(
        import
            .items()
            .iter()
            .all(|item| !left_out.contains(&item.kind))
    );
    assert_eq!(
        import.notes().len(),
        3,
        "one note per kind: {:?}",
        import.notes()
    );
    let bunny = common::ours(&import, BIG_BUCK_BUNNY);
    let bunny = import
        .items()
        .iter()
        .find(|item| item.id == bunny)
        .expect("imported");
    assert_eq!(
        bunny.links.parent_id,
        Some(common::ours(&import, MOVIES)),
        "the album's place goes to its parent's library"
    );
}

/// Fields Jellyfin keeps only in an item's `Data` JSON: a collection's
/// `DisplayOrder` and a video's `AspectRatio`.
#[test]
fn display_order_and_aspect_ratio_come_from_data() {
    let installation = tempfile::tempdir().expect("a folder");
    let program_data = common::copy_program_data(installation.path());
    let connection = Connection::open(program_data.join("data/jellyfin.db")).expect("opens");
    for (id, field, value) in [
        (HEAT, "AspectRatio", "2.39:1"),
        (COLLECTION, "DisplayOrder", "SortName"),
    ] {
        let id = id.to_string().to_uppercase();
        let data: String = connection
            .query_row("SELECT Data FROM BaseItems WHERE Id = ?1", [&id], |row| {
                row.get(0)
            })
            .expect("the item has Data");
        let mut data: serde_json::Value = serde_json::from_str(&data).expect("JSON");
        data[field] = serde_json::Value::from(value);
        connection
            .execute(
                "UPDATE BaseItems SET Data = ?1 WHERE Id = ?2",
                (data.to_string(), &id),
            )
            .expect("updates Data");
    }
    drop(connection);
    let folder = tempfile::tempdir().expect("a folder");
    let config_dir = folder.path().join("config");
    let target = ImportTarget {
        data_dir: folder.path(),
        config_dir: &config_dir,
        trickplay_dir: &foxden_core::TrickplayStore::default_root(
            &foxden_core::ServerPaths::internal_data_dir_of(folder.path()),
        ),
    };
    let import = JellyfinImport::read(&source_at(program_data), &target).expect("reads");
    let imported = |id: Uuid| {
        let ours = common::ours(&import, id);
        import
            .items()
            .iter()
            .find(|item| item.id == ours)
            .expect("imported")
    };
    assert_eq!(imported(HEAT).aspect_ratio.as_deref(), Some("2.39:1"));
    assert_eq!(
        imported(COLLECTION)
            .box_set
            .as_ref()
            .and_then(|box_set| box_set.display_order.as_deref()),
        Some("SortName")
    );
}

/// `Peoples.PersonType` is null where `MigrateLibraryDb` found no type;
/// such a credit is kept with an unknown kind, as Jellyfin reads it.
#[test]
fn a_person_without_a_type_is_kept() {
    let installation = tempfile::tempdir().expect("a folder");
    let program_data = common::copy_program_data(installation.path());
    let connection = Connection::open(program_data.join("data/jellyfin.db")).expect("opens");
    connection
        .execute(
            "UPDATE Peoples SET PersonType = NULL WHERE Name = 'Fixture Director'",
            [],
        )
        .expect("clears the type");
    drop(connection);
    let folder = tempfile::tempdir().expect("a folder");
    let config_dir = folder.path().join("config");
    let target = ImportTarget {
        data_dir: folder.path(),
        config_dir: &config_dir,
        trickplay_dir: &foxden_core::TrickplayStore::default_root(
            &foxden_core::ServerPaths::internal_data_dir_of(folder.path()),
        ),
    };
    let import = JellyfinImport::read(&source_at(program_data), &target).expect("reads");
    let heat = common::ours(&import, HEAT);
    let heat = import
        .items()
        .iter()
        .find(|item| item.id == heat)
        .expect("imported");
    let kinds: Vec<(&str, PersonKind)> = heat
        .people
        .iter()
        .map(|person| (person.name.as_str(), person.kind))
        .collect();
    assert_eq!(
        kinds,
        [
            ("Fixture Actor", PersonKind::Actor),
            ("Fixture Director", PersonKind::Unknown),
        ],
        "both credits kept"
    );
}
