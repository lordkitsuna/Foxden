//! The activity log's pages and their totals.

use foxden_db::ActivityQuery;
use foxden_db::Database;
use foxden_db::NewActivity;
use sqlx::PgPool;
use uuid::Uuid;

fn entry(name: &str) -> NewActivity {
    NewActivity {
        name: name.to_owned(),
        overview: None,
        short_overview: None,
        kind: "SessionStarted".to_owned(),
        user_id: Uuid::nil(),
        item_id: None,
        severity: "Information".to_owned(),
    }
}

/// A page without rows still says how many entries match, as Jellyfin's
/// `GetPagedResultAsync` does: past the end, and for `limit=0`.
#[foxden_test_database::test]
async fn an_empty_page_counts_every_match(pool: PgPool) {
    let database = Database::from_pool(pool).await.expect("database");
    let log = database.activity_log();
    for name in ["one", "two", "three"] {
        log.create(&entry(name)).await.expect("added");
    }
    let first = log
        .page(ActivityQuery {
            start_index: 0,
            limit: 2,
            ..ActivityQuery::default()
        })
        .await
        .expect("read");
    assert_eq!(first.entries.len(), 2, "a page of two");
    assert_eq!(first.total, 3, "every match counted");
    let counted = log
        .page(ActivityQuery {
            start_index: 0,
            limit: 0,
            ..ActivityQuery::default()
        })
        .await
        .expect("read");
    assert!(counted.entries.is_empty(), "no rows asked for");
    assert_eq!(counted.total, 3, "every match counted");
    let past = log
        .page(ActivityQuery {
            start_index: 5,
            limit: 2,
            ..ActivityQuery::default()
        })
        .await
        .expect("read");
    assert!(past.entries.is_empty(), "past the end");
    assert_eq!(past.total, 3, "every match counted");
}
