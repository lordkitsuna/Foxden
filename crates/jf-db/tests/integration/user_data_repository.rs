//! `UserDataRepository`: reading and replacing a user's data for a key.

use chrono::TimeZone;
use chrono::Utc;
use jf_core::UserItemData;
use jf_core::UserRating;
use jf_db::Database;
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

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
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
