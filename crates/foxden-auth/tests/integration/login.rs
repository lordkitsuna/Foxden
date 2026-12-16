//! Logging in by name against the database, in Jellyfin's check order.

use chrono::NaiveDate;
use chrono::Utc;
use foxden_auth::DEFAULT_METHOD;
use foxden_auth::LoginContext;
use foxden_auth::LoginError;
use foxden_auth::PasswordHash;
use foxden_db::Database;
use sqlx::PgPool;
use uuid::Uuid;

const PROVIDER: &str = "Jellyfin.Server.Implementations.Users.DefaultAuthenticationProvider";

async fn add_user(pool: &PgPool, name: &str, hash: Option<&str>) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, username, password_hash, authentication_provider_id,
                            password_reset_provider_id)
         VALUES ($1, $2, $3, $4, 'Default')",
    )
    .bind(id)
    .bind(name)
    .bind(hash)
    .bind(PROVIDER)
    .execute(pool)
    .await
    .expect("user");
    id
}

fn context(is_local: bool) -> LoginContext {
    LoginContext {
        is_local,
        now: Utc::now(),
        // A Monday, 10:00.
        local_now: NaiveDate::from_ymd_opt(2026, 11, 16)
            .and_then(|date| date.and_hms_opt(10, 0, 0))
            .expect("date"),
        new_session: true,
    }
}

async fn column<T>(pool: &PgPool, sql: &'static str, id: Uuid) -> T
where
    T: for<'r> sqlx::Decode<'r, sqlx::Postgres> + sqlx::Type<sqlx::Postgres> + Send + Unpin,
{
    sqlx::query_scalar(sql)
        .bind(id)
        .fetch_one(pool)
        .await
        .expect("query")
}

#[foxden_test_database::test]
async fn password_login_rehashes_and_records_the_login(pool: PgPool) {
    let database = Database::from_pool(pool.clone()).await.expect("database");
    let old = PasswordHash::create_pbkdf2_sha512("secret", b"0123456789abcdef", 1000).to_string();
    let id = add_user(&pool, "Erin", Some(&old)).await;
    sqlx::query("UPDATE users SET invalid_login_attempt_count = 2 WHERE id = $1")
        .bind(id)
        .execute(&pool)
        .await
        .expect("count");

    let user = foxden_auth::authenticate_by_name(&database, "ERIN", "secret", context(true))
        .await
        .expect("login");
    assert_eq!(user.id, id, "found by normalized name");
    assert_eq!(user.invalid_login_attempt_count, 0);
    assert!(user.last_login_date.is_some());

    let stored: String = column(&pool, "SELECT password_hash FROM users WHERE id = $1", id).await;
    assert_ne!(stored, old, "rehashed");
    let rehashed = PasswordHash::parse(&stored).expect("hash");
    assert!(!rehashed.needs_rehash());
    assert!(rehashed.verify("secret").expect("verify"));
    assert_eq!(rehashed.id, DEFAULT_METHOD, "Argon2id after login");
    let count: i32 = column(
        &pool,
        "SELECT invalid_login_attempt_count FROM users WHERE id = $1",
        id,
    )
    .await;
    assert_eq!(count, 0);
}

#[foxden_test_database::test]
async fn no_password_means_an_empty_one(pool: PgPool) {
    let database = Database::from_pool(pool.clone()).await.expect("database");
    add_user(&pool, "open", None).await;
    foxden_auth::authenticate_by_name(&database, "open", "", context(true))
        .await
        .expect("empty password");
    assert!(matches!(
        foxden_auth::authenticate_by_name(&database, "open", "x", context(true)).await,
        Err(LoginError::InvalidCredentials)
    ));
    assert!(matches!(
        foxden_auth::authenticate_by_name(&database, "nobody", "", context(true)).await,
        Err(LoginError::InvalidCredentials)
    ));
    assert!(matches!(
        foxden_auth::authenticate_by_name(&database, " ", "", context(true)).await,
        Err(LoginError::BlankUsername)
    ));
}

#[foxden_test_database::test]
async fn failures_lock_the_user_out(pool: PgPool) {
    let database = Database::from_pool(pool.clone()).await.expect("database");
    let hash = PasswordHash::create("secret").to_string();
    let id = add_user(&pool, "erin", Some(&hash)).await;
    sqlx::query("UPDATE users SET login_attempts_before_lockout = 2 WHERE id = $1")
        .bind(id)
        .execute(&pool)
        .await
        .expect("limit");
    assert!(matches!(
        foxden_auth::authenticate_by_name(&database, "erin", "wrong", context(true)).await,
        Err(LoginError::InvalidCredentials)
    ));
    // The attempt that reaches the limit says so (for `UserLockedOut`).
    let locking =
        foxden_auth::authenticate_by_name(&database, "erin", "wrong", context(true)).await;
    assert!(
        matches!(&locking, Err(LoginError::LockedOut { user_id, username }) if *user_id == id && username == "erin"),
        "{locking:?}"
    );
    let disabled: bool = column(&pool, "SELECT is_disabled FROM users WHERE id = $1", id).await;
    assert!(disabled, "locked out at the limit");
    // Disabled is checked before the password result, so even the right
    // password is refused now, and no longer counted.
    let error = foxden_auth::authenticate_by_name(&database, "erin", "secret", context(true))
        .await
        .expect_err("disabled");
    assert_eq!(
        error.to_string(),
        "The erin account is currently disabled. Please consult with your administrator."
    );
    let count: i32 = column(
        &pool,
        "SELECT invalid_login_attempt_count FROM users WHERE id = $1",
        id,
    )
    .await;
    assert_eq!(count, 2);
}

#[foxden_test_database::test]
async fn access_checks_come_before_the_password(pool: PgPool) {
    let database = Database::from_pool(pool.clone()).await.expect("database");
    let id = add_user(&pool, "kid", None).await;
    sqlx::query("UPDATE users SET enable_remote_access = false WHERE id = $1")
        .bind(id)
        .execute(&pool)
        .await
        .expect("remote");
    assert!(matches!(
        foxden_auth::authenticate_by_name(&database, "kid", "wrong", context(false)).await,
        Err(LoginError::RemoteAccessDenied)
    ));
    foxden_auth::authenticate_by_name(&database, "kid", "", context(true))
        .await
        .expect("from the LAN");

    sqlx::query(
        "INSERT INTO access_schedules (user_id, day_of_week, start_hour, end_hour)
         VALUES ($1, 'Weekend', 0, 24)",
    )
    .bind(id)
    .execute(&pool)
    .await
    .expect("schedule");
    assert!(matches!(
        foxden_auth::authenticate_by_name(&database, "kid", "", context(true)).await,
        Err(LoginError::OutsideSchedule)
    ));
}

#[foxden_test_database::test]
async fn other_providers_fail_and_empty_ones_become_default(pool: PgPool) {
    let database = Database::from_pool(pool.clone()).await.expect("database");
    let ldap = add_user(&pool, "ldap", None).await;
    sqlx::query(
        "UPDATE users SET authentication_provider_id = 'Jellyfin.Plugin.LDAP' WHERE id = $1",
    )
    .bind(ldap)
    .execute(&pool)
    .await
    .expect("provider");
    assert!(matches!(
        foxden_auth::authenticate_by_name(&database, "ldap", "", context(true)).await,
        Err(LoginError::InvalidCredentials)
    ));

    let blank = add_user(&pool, "blank", None).await;
    sqlx::query("UPDATE users SET authentication_provider_id = '' WHERE id = $1")
        .bind(blank)
        .execute(&pool)
        .await
        .expect("provider");
    let user = foxden_auth::authenticate_by_name(&database, "blank", "", context(true))
        .await
        .expect("login");
    assert_eq!(user.authentication_provider_id, PROVIDER);
    let stored: String = column(
        &pool,
        "SELECT authentication_provider_id FROM users WHERE id = $1",
        blank,
    )
    .await;
    assert_eq!(stored, PROVIDER);
}

#[foxden_test_database::test]
async fn administrators_are_never_locked_out(pool: PgPool) {
    let database = Database::from_pool(pool.clone()).await.expect("database");
    let hash = PasswordHash::create("secret").to_string();
    let id = add_user(&pool, "boss", Some(&hash)).await;
    sqlx::query(
        "UPDATE users SET is_administrator = true, login_attempts_before_lockout = 2 WHERE id = $1",
    )
    .bind(id)
    .execute(&pool)
    .await
    .expect("admin");
    for _ in 0..3 {
        assert!(matches!(
            foxden_auth::authenticate_by_name(&database, "boss", "wrong", context(true)).await,
            Err(LoginError::InvalidCredentials)
        ));
    }
    let disabled: bool = column(&pool, "SELECT is_disabled FROM users WHERE id = $1", id).await;
    assert!(!disabled, "an administrator stays enabled (M1 review, C)");
    let count: i32 = column(
        &pool,
        "SELECT invalid_login_attempt_count FROM users WHERE id = $1",
        id,
    )
    .await;
    assert_eq!(count, 3, "failures are still counted");
    foxden_auth::authenticate_by_name(&database, "boss", "secret", context(true))
        .await
        .expect("the right password still works");
}
