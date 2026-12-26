//! Kept audio fingerprints (`EpisodeFingerprintRepository`, ADR 0031,
//! migration 0049): stored as taken, gone with the item or when its file
//! changes.

use chrono::DateTime;
use chrono::TimeDelta;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::PathCase;
use foxden_db::Database;
use foxden_db::StoredFingerprints;
use sqlx::PgPool;

fn episode(path: &str) -> Item {
    let id =
        ItemId::from_key(ItemKind::Episode, path, "/config", PathCase::Sensitive).expect("a type");
    let mut item = Item::new(id, ItemKind::Episode, "E1");
    item.path = Some(path.to_owned());
    item.run_time_ticks = Some(14_400_000_000);
    // Whole seconds: the database keeps microseconds.
    item.dates.date_modified = DateTime::from_timestamp(1_700_000_000, 0).expect("a time");
    item
}

fn taken(item: &Item) -> StoredFingerprints {
    StoredFingerprints {
        item_id: item.id,
        date_modified: item.dates.date_modified,
        run_time_ticks: 14_400_000_000,
        start: vec![1, 2, 0xFFFF_FFFF],
        end: vec![7, 8],
        end_offset_ticks: 10_800_000_000,
    }
}

#[foxden_test_database::test]
async fn fingerprints_are_kept_until_the_file_changes(pool: PgPool) {
    let database = Database::from_pool(pool).await.expect("migrations apply");
    let first = episode("/tv/Show/Season 1/E1.mkv");
    let second = episode("/tv/Show/Season 1/E2.mkv");
    let items = database.items();
    items.save(&first).await.expect("saves");
    items.save(&second).await.expect("saves");
    let fingerprints = database.episode_fingerprints();
    let stored = taken(&first);
    fingerprints.save(&stored).await.expect("stores");
    fingerprints.save(&taken(&second)).await.expect("stores");

    let found = fingerprints
        .of_items(&[first.id, second.id])
        .await
        .expect("reads");
    assert_eq!(found.len(), 2, "both kept");
    assert_eq!(found.get(&first.id), Some(&stored), "read back as taken");
    assert!(
        stored.is_current(first.dates.date_modified, first.run_time_ticks),
        "taken from the file as it is"
    );
    assert!(
        !stored.is_current(first.dates.date_modified, Some(1)),
        "another run time makes other parts"
    );

    // Taken from a file that changed meanwhile: not stored.
    let mut late = taken(&second);
    late.date_modified -= TimeDelta::seconds(5);
    late.start = vec![9];
    fingerprints.save(&late).await.expect("runs");
    let found = fingerprints.of_items(&[second.id]).await.expect("reads");
    assert_eq!(found[&second.id].start, [1, 2, 0xFFFF_FFFF], "left alone");

    // A changed file drops them; a deleted item too.
    let mut changed = first.clone();
    changed.dates.date_modified += TimeDelta::seconds(5);
    items.save(&changed).await.expect("saves");
    items.delete(second.id).await.expect("deletes");
    assert!(
        fingerprints
            .of_items(&[first.id, second.id])
            .await
            .expect("reads")
            .is_empty(),
        "gone with the file's change and with the item"
    );
}
