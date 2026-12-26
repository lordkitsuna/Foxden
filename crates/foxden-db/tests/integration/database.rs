//! `Database`'s pools: time limits for requests, none for background work.

use std::time::Duration;

use foxden_db::Database;
use foxden_db::PoolOptions;
use sqlx::PgPool;

const OPTIONS: PoolOptions = PoolOptions {
    max_connections: 2,
    acquire_timeout: Duration::from_secs(5),
};

async fn setting(pool: &PgPool, name: &str) -> String {
    sqlx::query_scalar("SELECT current_setting($1)")
        .bind(name)
        .fetch_one(pool)
        .await
        .expect("reads the setting")
}

#[foxden_test_database::test]
async fn requests_have_time_limits_and_background_work_none(pool: PgPool) {
    let connect = (*pool.connect_options()).clone();
    let database = Database::connect_with(connect, OPTIONS)
        .await
        .expect("connects and migrates");
    assert_eq!(setting(database.pool(), "statement_timeout").await, "30s");
    assert_eq!(
        setting(database.pool(), "idle_in_transaction_session_timeout").await,
        "1min"
    );
    let background = database.another_pool();
    assert_eq!(setting(background.pool(), "statement_timeout").await, "0");
    assert_eq!(
        setting(background.pool(), "idle_in_transaction_session_timeout").await,
        "0"
    );
    // A backup's snapshot runs on the request pool and works.
    let mut export = database.begin_export().await.expect("begins");
    assert!(
        !export.tables().await.expect("lists").is_empty(),
        "the schema's tables"
    );
}
