//! `UserDataRepository`: reading and replacing a user's data for a key.

use chrono::TimeZone;
use chrono::Utc;
use foxden_core::UserItemData;
use foxden_core::UserRating;
use foxden_db::Database;
use sqlx::PgPool;
use uuid::Uuid;

async fn database_with_user(pool: PgPool) -> (Database, Uuid) {
    let user = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, username, authentication_provider_id, password_reset_provider_id)
         VALUES ($1, 'erin', 'Default', 'Default')",
    )
    .bind(user)
    .execute(&pool)
    .await
    .expect("user");
    let db = Database::from_pool(pool).await.expect("migrates");
    (db, user)
}

#[foxden_test_database::test]
async fn saved_data_reads_back(pool: PgPool) {
    let (db, user) = database_with_user(pool.clone()).await;
    assert_eq!(
        db.user_data().get(user, "tt0113277").await.expect("reads"),
        None,
        "nothing recorded yet"
    );
    let mut data = UserItemData::new("tt0113277".to_owned());
    data.played = true;
    data.play_count = 2;
    data.playback_position_ticks = 1234;
    data.is_favorite = true;
    data.rating = Some(UserRating::try_new(7.5).expect("valid"));
    data.last_played_date = Utc.timestamp_opt(1_700_000_000, 0).single();
    data.audio_stream_index = Some(1);
    data.subtitle_stream_index = Some(3);
    db.user_data().save(user, &data).await.expect("saves");
    let stored = db.user_data().get(user, "tt0113277").await.expect("reads");
    assert_eq!(stored.as_ref(), Some(&data));

    sqlx::query("UPDATE user_data SET retention_date = now()")
        .execute(&pool)
        .await
        .expect("marks for pruning");
    data.set_likes(Some(false));
    data.played = false;
    db.user_data().save(user, &data).await.expect("replaces");
    let stored = db.user_data().get(user, "tt0113277").await.expect("reads");
    assert_eq!(stored, Some(data));
    let row: (Option<bool>, bool) = sqlx::query_as(
        "SELECT likes, retention_date IS NULL FROM user_data WHERE data_key = 'tt0113277'",
    )
    .fetch_one(&pool)
    .await
    .expect("row");
    assert_eq!(
        row,
        (Some(false), true),
        "likes follow the rating; saving keeps the key"
    );
    assert_eq!(
        db.user_data()
            .get(Uuid::new_v4(), "tt0113277")
            .await
            .expect("reads"),
        None,
        "other users have their own data"
    );
}

async fn add_item(pool: &PgPool, parent: Option<Uuid>, key: &str) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO items (id, kind, name, parent_id, user_data_key)
         VALUES ($1, 'Movie', 'Heat', $2, $3)",
    )
    .bind(id)
    .bind(parent)
    .bind(key)
    .execute(pool)
    .await
    .expect("item");
    id
}

async fn retention_set(pool: &PgPool, key: &str) -> bool {
    sqlx::query_scalar("SELECT retention_date IS NOT NULL FROM user_data WHERE data_key = $1")
        .bind(key)
        .fetch_one(pool)
        .await
        .expect("row")
}

#[foxden_test_database::test]
async fn data_of_removed_media_is_marked_and_pruned(pool: PgPool) {
    let (db, user) = database_with_user(pool.clone()).await;
    let folder = add_item(&pool, None, "folder").await;
    add_item(&pool, Some(folder), "child").await;
    let shared = add_item(&pool, None, "shared").await;
    add_item(&pool, None, "shared").await;
    let renamed = add_item(&pool, None, "old-id").await;
    for key in ["folder", "child", "shared", "old-id", "new-id"] {
        db.user_data()
            .save(user, &UserItemData::new(key.to_owned()))
            .await
            .expect("saves");
    }
    sqlx::query("DELETE FROM items WHERE id = ANY($1)")
        .bind(vec![folder, shared])
        .execute(&pool)
        .await
        .expect("deletes");
    sqlx::query("UPDATE items SET user_data_key = 'new-id' WHERE id = $1")
        .bind(renamed)
        .execute(&pool)
        .await
        .expect("takes another key");
    assert!(retention_set(&pool, "folder").await, "a removed item");
    assert!(retention_set(&pool, "child").await, "its child, by cascade");
    assert!(
        !retention_set(&pool, "shared").await,
        "another item keeps it"
    );
    assert!(retention_set(&pool, "old-id").await, "a key given up");
    assert!(!retention_set(&pool, "new-id").await, "a key taken");

    assert_eq!(
        db.user_data()
            .prune_detached(Utc::now() - chrono::TimeDelta::days(90))
            .await
            .expect("prunes"),
        0,
        "nothing old enough yet"
    );
    add_item(&pool, None, "child").await;
    sqlx::query("UPDATE user_data SET retention_date = now() - interval '91 days'")
        .execute(&pool)
        .await
        .expect("ages");
    db.user_data()
        .prune_detached(Utc::now() - chrono::TimeDelta::days(90))
        .await
        .expect("prunes");
    let mut left: Vec<String> = sqlx::query_scalar("SELECT data_key FROM user_data")
        .fetch_all(&pool)
        .await
        .expect("keys");
    left.sort();
    assert_eq!(
        left,
        ["child", "new-id", "shared"],
        "data an item uses again stays"
    );
}

/// An item that takes another key takes its data along; a user's data
/// in use at the new key wins, a detached row there gives way.
#[foxden_test_database::test]
async fn data_follows_an_items_new_key(pool: PgPool) {
    let (db, user) = database_with_user(pool.clone()).await;
    let album = add_item(&pool, None, "Artist-Album").await;
    let mut played = UserItemData::new("Artist-Album".to_owned());
    played.is_favorite = true;
    db.user_data().save(user, &played).await.expect("saves");
    db.user_data()
        .save(user, &UserItemData::new("MusicAlbum-old".to_owned()))
        .await
        .expect("saves");
    sqlx::query("UPDATE user_data SET retention_date = now() WHERE data_key = 'MusicAlbum-old'")
        .execute(&pool)
        .await
        .expect("detached");
    sqlx::query("UPDATE items SET user_data_key = 'MusicAlbum-old' WHERE id = $1")
        .bind(album)
        .execute(&pool)
        .await
        .expect("takes another key");
    let moved = db
        .user_data()
        .get(user, "MusicAlbum-old")
        .await
        .expect("reads")
        .expect("moved");
    assert!(moved.is_favorite, "the data in use, not the detached row");
    assert!(!retention_set(&pool, "MusicAlbum-old").await);
    let left: i64 =
        sqlx::query_scalar("SELECT count(*) FROM user_data WHERE data_key = 'Artist-Album'")
            .fetch_one(&pool)
            .await
            .expect("counted");
    assert_eq!(left, 0, "nothing left behind");
}

/// Gives items new keys in one statement, as a scan's upsert of a batch
/// (`queries/item_save.sql`) does.
async fn rekey(pool: &PgPool, moves: &[(Uuid, &str)]) {
    let ids: Vec<Uuid> = moves.iter().map(|(id, _)| *id).collect();
    let keys: Vec<String> = moves.iter().map(|(_, key)| (*key).to_owned()).collect();
    sqlx::query(
        "INSERT INTO items (id, kind, name, user_data_key)
         SELECT id, 'Episode', 'Episode', key FROM unnest($1::uuid[], $2::text[]) AS m(id, key)
         ON CONFLICT (id) DO UPDATE SET user_data_key = EXCLUDED.user_data_key",
    )
    .bind(ids)
    .bind(keys)
    .execute(pool)
    .await
    .expect("re-keyed");
}

/// The play count stored at `key` (0 without data).
async fn played_count(db: &Database, user: Uuid, key: &str) -> i32 {
    db.user_data()
        .get(user, key)
        .await
        .expect("reads")
        .map_or(0, |data| data.play_count)
}

/// The play counts at `keys`, in order.
async fn counts(db: &Database, user: Uuid, keys: &[&str]) -> Vec<i32> {
    let mut found = Vec::new();
    for key in keys {
        found.push(played_count(db, user, key).await);
    }
    found
}

/// Items saved with episode-like keys, each played a different number of
/// times (1, 2, ...).
async fn played_items(pool: &PgPool, db: &Database, user: Uuid, keys: &[&str]) -> Vec<Uuid> {
    let mut ids = Vec::new();
    for (n, key) in keys.iter().enumerate() {
        ids.push(add_item(pool, None, key).await);
        let mut data = UserItemData::new((*key).to_owned());
        data.played = true;
        data.play_count = i32::try_from(n).expect("small") + 1;
        db.user_data().save(user, &data).await.expect("saves");
    }
    ids
}

/// A second season renumbered as the first's continuation (S02E01 ->
/// S01E03, an NFO following its provider's new order).
#[foxden_test_database::test]
async fn data_follows_a_season_folded_into_the_first(pool: PgPool) {
    let (db, user) = database_with_user(pool.clone()).await;
    let old = ["s001001", "s001002", "s002001", "s002002"];
    let new = ["s001001", "s001002", "s001003", "s001004"];
    let ids = played_items(&pool, &db, user, &old).await;
    let moves: Vec<(Uuid, &str)> = ids.iter().copied().zip(new).collect();
    rekey(&pool, &moves).await;
    assert_eq!(counts(&db, user, &new).await, vec![1, 2, 3, 4]);
}

/// Episodes renumbered down by one (E2 -> E1, E3 -> E2): each keeps its
/// own data, not its neighbour's.
#[foxden_test_database::test]
async fn data_follows_episodes_shifted_by_one(pool: PgPool) {
    let (db, user) = database_with_user(pool.clone()).await;
    let old = ["e002", "e003", "e004"];
    let new = ["e001", "e002", "e003"];
    let ids = played_items(&pool, &db, user, &old).await;
    let moves: Vec<(Uuid, &str)> = ids.iter().copied().zip(new).collect();
    rekey(&pool, &moves).await;
    assert_eq!(counts(&db, user, &new).await, vec![1, 2, 3]);
}

/// Episodes renumbered up by one into a key an unchanged episode still
/// holds: that one keeps its data, the moved one's waits detached.
#[foxden_test_database::test]
async fn data_stays_where_an_unchanged_item_holds_the_key(pool: PgPool) {
    let (db, user) = database_with_user(pool.clone()).await;
    let ids = played_items(&pool, &db, user, &["e001", "e002"]).await;
    rekey(&pool, &[(ids[1], "e001")]).await;
    assert_eq!(counts(&db, user, &["e001", "e002"]).await, vec![1, 2]);
    assert!(!retention_set(&pool, "e001").await, "in use");
    assert!(retention_set(&pool, "e002").await, "no item holds it");
}
