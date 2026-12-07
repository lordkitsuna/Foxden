//! Stored keyframes (`ItemRepository::save_keyframes`, `keyframes_of`).

use jf_core::Item;
use jf_core::ItemId;
use jf_core::ItemKind;
use jf_core::KeyframeData;
use jf_core::PathCase;
use jf_db::Database;
use jf_db::ItemKeyframes;
use sqlx::PgPool;

fn movie(path: &str) -> Item {
    let id = ItemId::from_key(ItemKind::Movie, path, "/config", PathCase::Sensitive)
        .expect("movies have a type");
    Item::new(id, ItemKind::Movie, "Heat")
}

fn keyframes(ticks: Vec<i64>) -> Option<KeyframeData> {
    KeyframeData::new(120_000_000, ticks)
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn keyframes_round_trip_and_get_replaced(pool: PgPool) {
    let database = Database::from_pool(pool).await.expect("migrations apply");
    let heat = movie("/movies/Heat.mkv");
    let ronin = movie("/movies/Ronin.mkv");
    database
        .items()
        .save_many(&[heat.clone(), ronin.clone()])
        .await
        .unwrap();
    let saved = ItemKeyframes {
        item: heat.id,
        keyframes: keyframes(vec![0, 15_000_000, 40_000_000]),
    };
    let nothing = ItemKeyframes {
        item: ronin.id,
        keyframes: None,
    };
    let written = database
        .items()
        .save_keyframes(&[&saved, &nothing])
        .await
        .unwrap();
    assert_eq!(written, 1, "one row; none for a file without keyframes");
    let loaded = database.items().keyframes_of(heat.id).await.unwrap();
    assert_eq!(loaded, saved.keyframes);
    assert_eq!(database.items().keyframes_of(ronin.id).await.unwrap(), None);
    let reprobed = ItemKeyframes {
        item: heat.id,
        keyframes: None,
    };
    let written = database.items().save_keyframes(&[&reprobed]).await.unwrap();
    assert_eq!(written, 1, "the old row deleted");
    assert_eq!(database.items().keyframes_of(heat.id).await.unwrap(), None);
    database.items().save_keyframes(&[&saved]).await.unwrap();
    database.items().delete(heat.id).await.unwrap();
    assert_eq!(
        database.items().keyframes_of(heat.id).await.unwrap(),
        None,
        "deleted with the item"
    );
}
