//! The users/auth schema (migration 0001): constraints and cascades.

use sqlx::PgPool;
use uuid::Uuid;

async fn insert_user(pool: &PgPool, username: &str) -> sqlx::Result<Uuid> {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, username, authentication_provider_id, password_reset_provider_id)
         VALUES ($1, $2, 'Default', 'Default')",
    )
    .bind(id)
    .bind(username)
    .execute(pool)
    .await?;
    Ok(id)
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn new_users_get_jellyfin_defaults(pool: PgPool) -> sqlx::Result<()> {
    let id = insert_user(&pool, "alice").await?;
    let (mode, sync_play, hide_played, internal_id): (String, String, bool, i64) = sqlx::query_as(
        "SELECT subtitle_mode, sync_play_access, hide_played_in_latest, internal_id
         FROM users WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&pool)
    .await?;
    assert_eq!(mode, "Default");
    assert_eq!(sync_play, "CreateAndJoinGroups");
    assert!(hide_played);
    assert!(internal_id > 0, "internal_id is generated: {internal_id}");
    Ok(())
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn usernames_are_unique_ignoring_case(pool: PgPool) -> sqlx::Result<()> {
    insert_user(&pool, "Alice").await?;
    let duplicate = insert_user(&pool, "aLICE").await;
    assert!(duplicate.is_err(), "case-insensitive duplicate accepted");
    Ok(())
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn permissions_and_preferences_are_checked_and_cascade(pool: PgPool) -> sqlx::Result<()> {
    let id = insert_user(&pool, "bob").await?;
    sqlx::query(
        "INSERT INTO user_permissions (user_id, kind, value) VALUES ($1, 'IsAdministrator', true)",
    )
    .bind(id)
    .execute(&pool)
    .await?;
    let bad_kind = sqlx::query(
        "INSERT INTO user_permissions (user_id, kind, value) VALUES ($1, 'IsRoot', true)",
    )
    .bind(id)
    .execute(&pool)
    .await;
    assert!(bad_kind.is_err(), "unknown permission kind accepted");

    sqlx::query(
        "INSERT INTO user_preferences (user_id, kind, values) VALUES ($1, 'OrderedViews', $2)",
    )
    .bind(id)
    .bind(vec!["a".to_owned(), "b".to_owned()])
    .execute(&pool)
    .await?;
    let (values,): (Vec<String>,) =
        sqlx::query_as("SELECT values FROM user_preferences WHERE user_id = $1")
            .bind(id)
            .fetch_one(&pool)
            .await?;
    assert_eq!(values, ["a", "b"]);

    sqlx::query(
        "INSERT INTO devices (user_id, access_token, app_name, app_version, device_name, device_id)
         VALUES ($1, 'token', 'Jellyfin Web', '10.11.11', 'Firefox', 'dev-1')",
    )
    .bind(id)
    .execute(&pool)
    .await?;
    sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(id)
        .execute(&pool)
        .await?;
    let (left,): (i64,) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM user_permissions) + (SELECT count(*) FROM user_preferences)
              + (SELECT count(*) FROM devices)",
    )
    .fetch_one(&pool)
    .await?;
    assert_eq!(left, 0, "rows left after deleting the user");
    Ok(())
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn access_schedule_hours_are_bounded(pool: PgPool) -> sqlx::Result<()> {
    let id = insert_user(&pool, "carol").await?;
    let insert = |hour: f64| {
        sqlx::query(
            "INSERT INTO access_schedules (user_id, day_of_week, start_hour, end_hour)
             VALUES ($1, 'Weekday', 0, $2)",
        )
        .bind(id)
        .bind(hour)
        .execute(&pool)
    };
    insert(23.5).await?;
    assert!(insert(25.0).await.is_err(), "hour 25 accepted");
    Ok(())
}
