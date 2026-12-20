//! Loading users for authorization.

use foxden_core::DynamicDayOfWeek;
use foxden_core::PermissionKind;
use foxden_db::Database;
use foxden_db::UserDeletion;
use sqlx::PgPool;
use uuid::Uuid;

#[foxden_test_database::test]
async fn access_has_defaults_permissions_and_schedules(pool: PgPool) {
    let database = Database::from_pool(pool.clone()).await.expect("database");
    let user = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, username, authentication_provider_id, password_reset_provider_id, is_administrator)
         VALUES ($1, 'erin', 'Default', 'Default', true)",
    )
    .bind(user)
    .execute(&pool)
    .await
    .expect("user");
    sqlx::query(
        "INSERT INTO access_schedules (user_id, day_of_week, start_hour, end_hour)
         VALUES ($1, 'Weekend', 8, 20), ($1, 'Monday', 0, 1.5)",
    )
    .bind(user)
    .execute(&pool)
    .await
    .expect("schedules");

    let access = database
        .users()
        .access(user)
        .await
        .expect("query")
        .expect("user");
    assert_eq!(access.username, "erin");
    assert!(access.has_permission(PermissionKind::IsAdministrator));
    assert!(
        access.has_permission(PermissionKind::EnableRemoteAccess),
        "default on"
    );
    assert!(
        !access.has_permission(PermissionKind::IsDisabled),
        "default off"
    );
    let days: Vec<_> = access
        .access_schedules
        .iter()
        .map(|s| s.day_of_week)
        .collect();
    assert_eq!(days, [DynamicDayOfWeek::Weekend, DynamicDayOfWeek::Monday]);
    assert!((access.access_schedules[1].end_hour - 1.5).abs() < f64::EPSILON);

    assert!(
        database
            .users()
            .access(Uuid::new_v4())
            .await
            .expect("query")
            .is_none()
    );
}

async fn insert_user(pool: &PgPool, name: &str, administrator: bool) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, username, authentication_provider_id, password_reset_provider_id, is_administrator)
         VALUES ($1, $2, 'Default', 'Default', $3)",
    )
    .bind(id)
    .bind(name)
    .bind(administrator)
    .execute(pool)
    .await
    .expect("user");
    id
}

/// Two administrators deleted at once: the second waits for the first and
/// is refused, so one administrator is left.
#[foxden_test_database::test]
async fn deleting_both_administrators_at_once_keeps_one(pool: PgPool) {
    let database = Database::from_pool(pool.clone()).await.expect("database");
    let first = insert_user(&pool, "erin", true).await;
    let second = insert_user(&pool, "sam", true).await;
    insert_user(&pool, "kim", false).await;
    let users = database.users();
    let (one, other) = tokio::join!(users.delete(first), users.delete(second));
    let mut outcomes = [one.expect("deletes"), other.expect("deletes")];
    outcomes.sort_by_key(|outcome| matches!(outcome, UserDeletion::LastAdministrator));
    assert_eq!(
        outcomes,
        [
            UserDeletion::Deleted {
                device_ids: Vec::new()
            },
            UserDeletion::LastAdministrator
        ]
    );
    assert_eq!(users.counts().await.expect("counts").administrators, 1);
    assert_eq!(
        users.delete(Uuid::new_v4()).await.expect("query"),
        UserDeletion::Missing
    );
}
