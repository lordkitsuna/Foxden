//! P18.4a: the fixture's items imported, shaped as a scan here makes
//! them, with their links, values, people, locked fields and keys.

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::path::Path;

use jf_core::Item;
use jf_core::ItemId;
use jf_core::ItemKind;
use jf_core::MetadataField;
use jf_core::PathCase;
use jf_core::PersonKind;
use jf_db::Database;
use jf_db::ItemQuery;
use jf_import::ImportTarget;
use jf_import::JellyfinImport;
use jf_import::JellyfinSource;
use jf_import::PathMapping;
use jf_import::SourceOptions;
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

/// The fixture imported into `database`, with `folder` as this server's
/// program data folder.
async fn import(database: &Database, folder: &Path) -> JellyfinImport {
    let config_dir = folder.join("config");
    let target = ImportTarget {
        data_dir: folder,
        config_dir: &config_dir,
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

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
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

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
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

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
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
        data_dir: Path::new("/srv/jellyfin-rs"),
        config_dir: &config_dir,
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
#[sqlx::test(migrator = "jf_db::MIGRATOR")]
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
