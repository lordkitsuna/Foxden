//! The Collections library: made once, and its box sets survive scans
//! (ADR 0016).

use std::path::Path;

use chrono::Utc;
use jf_core::Item;
use jf_core::ItemId;
use jf_core::ItemKind;
use jf_core::LibraryType;
use jf_core::PathCase;
use jf_db::Database;
use jf_library::CollectionsSettings;
use jf_library::IoPermits;
use jf_library::build::ChapterSettings;
use jf_library::build::SortSettings;
use jf_library::scan::ScanSettings;
use sqlx::PgPool;

const DATA_DIR: &str = "/srv/jellyfin";

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn made_once_and_box_sets_survive_scans(pool: PgPool) {
    let database = Database::from_pool(pool).await.expect("migrates");
    let sort = SortSettings::default();
    let settings = CollectionsSettings {
        data_dir: Path::new(DATA_DIR),
        path_case: PathCase::Sensitive,
        sort: &sort,
        now: Utc::now(),
    };
    let library = jf_library::collections_library(&database, &settings)
        .await
        .expect("makes");
    assert_eq!(library.name, "Collections");
    assert_eq!(library.library_type, Some(LibraryType::BoxSets));
    assert_eq!(
        library.options.path_infos[0].path,
        "/srv/jellyfin/data/collections"
    );
    assert!(!library.options.enable_realtime_monitor);
    let again = jf_library::collections_library(&database, &settings)
        .await
        .expect("finds");
    assert_eq!(again.id, library.id, "made once");
    let folder = database.items().get(library.id).await.expect("reads");
    assert_eq!(
        folder.map(|item| item.kind),
        Some(ItemKind::CollectionFolder)
    );
    let path = "/srv/jellyfin/data/collections/Heat [boxset]";
    let id = ItemId::from_key(ItemKind::BoxSet, path, DATA_DIR, PathCase::Sensitive).expect("id");
    let mut collection = Item::new(id, ItemKind::BoxSet, "Heat");
    collection.links.parent_id = Some(library.id);
    collection.links.top_parent_id = Some(library.id);
    database.items().save(&collection).await.expect("saves");
    let scan = ScanSettings {
        data_dir: Path::new(DATA_DIR),
        cache_dir: Path::new("/nonexistent/cache"),
        item_path_case: PathCase::Sensitive,
        person_path_case: PathCase::Insensitive,
        sort: &sort,
        permits: &IoPermits::new(1),
        now: Utc::now(),
        metadata_country_code: "US",
        metadata_language: "en",
        chapters: &ChapterSettings::default(),
        probe_hook: None,
        local_providers: &local_providers(),
        content_types: &[],
        refresh: &[],
    };
    let report = jf_library::scan::scan_library(&database, &library, &scan, &|_| {})
        .await
        .expect("scans");
    assert!(
        report.unreadable_folders.is_empty(),
        "its folder is not read"
    );
    assert_eq!(report.removed, 0);
    assert!(
        database.items().get(id).await.expect("reads").is_some(),
        "kept"
    );
}

fn local_providers() -> Vec<std::sync::Arc<dyn jf_library::build::LocalMetadataProvider>> {
    vec![std::sync::Arc::new(jf_library::build::NfoProvider)]
}

/// After scans, collections take their items' earliest date, genres and
/// least restrictive rating; a second pass changes nothing.
#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn collections_follow_their_items(pool: PgPool) {
    let database = Database::from_pool(pool).await.expect("migrates");
    let id =
        |kind, path: &str| ItemId::from_key(kind, path, DATA_DIR, PathCase::Sensitive).expect("id");
    let mut heat = Item::new(id(ItemKind::Movie, "/m/Heat.mkv"), ItemKind::Movie, "Heat");
    heat.ratings.official_rating = Some("R".to_owned());
    heat.dates.production_year = Some(1995);
    heat.values.genres = vec!["Crime".to_owned()];
    let mut up = Item::new(id(ItemKind::Movie, "/m/Up.mkv"), ItemKind::Movie, "Up");
    up.ratings.official_rating = Some("PG".to_owned());
    up.dates.production_year = Some(2009);
    up.values.genres = vec!["Family".to_owned()];
    let collection_id = id(ItemKind::BoxSet, "/c/Mixed [boxset]");
    let collection = Item::new(collection_id, ItemKind::BoxSet, "Mixed");
    let items = database.items();
    for item in [&heat, &up, &collection] {
        items.save(item).await.expect("saves");
    }
    database
        .linked_children()
        .set_children(collection_id, &[heat.id, up.id])
        .await
        .expect("links");
    let changed = jf_library::scan::refresh_linked_folders(&database, "us")
        .await
        .expect("refreshes");
    assert_eq!(changed, 1);
    let stored = items
        .get(collection_id)
        .await
        .expect("reads")
        .expect("stored");
    assert_eq!(stored.ratings.official_rating.as_deref(), Some("PG"));
    assert_eq!(stored.dates.production_year, Some(1995), "the earliest");
    assert_eq!(stored.values.genres, ["Crime", "Family"]);
    let again = jf_library::scan::refresh_linked_folders(&database, "us")
        .await
        .expect("refreshes");
    assert_eq!(again, 0, "nothing changed");
}
