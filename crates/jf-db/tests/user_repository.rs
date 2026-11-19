//! Loading users for authorization.

use jf_core::DynamicDayOfWeek;
use jf_core::PermissionKind;
use jf_db::Database;
use sqlx::PgPool;
use uuid::Uuid;

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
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
