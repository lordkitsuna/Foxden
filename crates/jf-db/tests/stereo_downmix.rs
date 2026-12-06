//! The per-device stereo downmix preference (ADR 0011).

use jf_db::Database;
use sqlx::PgPool;
use uuid::Uuid;

async fn user(pool: &PgPool, name: &str) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, username, authentication_provider_id, password_reset_provider_id)
         VALUES ($1, $2, 'Default', 'Default')",
    )
    .bind(id)
    .bind(name)
    .execute(pool)
    .await
    .expect("user");
    id
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn per_user_and_device(pool: PgPool) {
    let erin = user(&pool, "erin").await;
    let finn = user(&pool, "finn").await;
    let database = Database::from_pool(pool.clone()).await.expect("database");
    let downmix = database.stereo_downmix();
    assert!(
        !downmix.is_enabled(erin, "phone").await.expect("reads"),
        "off by default"
    );
    downmix.set(erin, "phone", true).await.expect("on");
    downmix.set(erin, "phone", true).await.expect("twice");
    assert!(downmix.is_enabled(erin, "phone").await.expect("reads"));
    assert!(
        !downmix.is_enabled(erin, "tv").await.expect("reads"),
        "another device"
    );
    assert!(
        !downmix.is_enabled(finn, "phone").await.expect("reads"),
        "another user"
    );
    downmix.set(erin, "phone", false).await.expect("off");
    downmix.set(erin, "phone", false).await.expect("off again");
    assert!(!downmix.is_enabled(erin, "phone").await.expect("reads"));
    downmix.set(finn, "tv", true).await.expect("on");
    sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(finn)
        .execute(&pool)
        .await
        .expect("deleted");
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM stereo_downmix_devices")
        .fetch_one(&pool)
        .await
        .expect("count");
    assert_eq!(rows, 0, "removed with the user");
}
