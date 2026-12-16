//! The startup wizard's first user against the database.

use foxden_auth::PasswordHash;
use foxden_auth::StartupUserError;
use foxden_core::PermissionKind;
use foxden_db::Database;
use sqlx::PgPool;

#[foxden_test_database::test]
async fn first_user_is_created_once_as_admin(pool: PgPool) {
    let database = Database::from_pool(pool).await.expect("database");
    let first = foxden_auth::ensure_first_user(&database, Some("jellyfin"))
        .await
        .expect("create");
    assert_eq!(first.username, "jellyfin");
    let again = foxden_auth::ensure_first_user(&database, Some("someone-else"))
        .await
        .expect("again");
    assert_eq!(again, first, "only one first user");
    let access = database
        .users()
        .access(first.id)
        .await
        .expect("query")
        .expect("user");
    for kind in [
        PermissionKind::IsAdministrator,
        PermissionKind::EnableContentDeletion,
        PermissionKind::EnableRemoteControlOfOtherUsers,
    ] {
        assert!(access.has_permission(kind), "{kind}");
    }
    let invalid = foxden_auth::ensure_first_user(
        &Database::from_pool(database.pool().clone())
            .await
            .expect("db"),
        None,
    )
    .await
    .expect("existing");
    assert_eq!(invalid.username, "jellyfin");
}

#[foxden_test_database::test]
async fn invalid_account_names_fall_back(pool: PgPool) {
    let database = Database::from_pool(pool).await.expect("database");
    let first = foxden_auth::ensure_first_user(&database, Some("bad name!"))
        .await
        .expect("create");
    assert_eq!(first.username, "MyJellyfinUser");
}

#[foxden_test_database::test]
async fn update_renames_and_sets_the_password(pool: PgPool) {
    let database = Database::from_pool(pool.clone()).await.expect("database");
    assert!(matches!(
        foxden_auth::update_first_user(&database, Some("erin"), Some("pw")).await,
        Err(StartupUserError::NoUser)
    ));
    let first = foxden_auth::ensure_first_user(&database, Some("jellyfin"))
        .await
        .expect("create");
    assert!(matches!(
        foxden_auth::update_first_user(&database, Some("erin"), Some("  ")).await,
        Err(StartupUserError::EmptyPassword)
    ));
    assert!(matches!(
        foxden_auth::update_first_user(&database, Some("bad name!"), Some("pw")).await,
        Err(StartupUserError::InvalidName)
    ));
    sqlx::query(
        "INSERT INTO users (id, username, authentication_provider_id, password_reset_provider_id)
         VALUES (gen_random_uuid(), 'Taken', 'Default', 'Default')",
    )
    .execute(&pool)
    .await
    .expect("second user");
    assert!(matches!(
        foxden_auth::update_first_user(&database, Some("TAKEN"), Some("pw")).await,
        Err(StartupUserError::NameTaken(_))
    ));

    foxden_auth::update_first_user(&database, Some("Erin"), Some("hunter2"))
        .await
        .expect("update");
    let renamed = database
        .users()
        .first()
        .await
        .expect("query")
        .expect("user");
    assert_eq!(renamed.username, "Erin");
    assert_eq!(renamed.id, first.id);
    let stored = database
        .users()
        .password_hash(first.id)
        .await
        .expect("query")
        .expect("hash");
    let hash = PasswordHash::parse(&stored).expect("parse");
    assert_eq!(
        hash.id, "ARGON2ID",
        "new passwords use Argon2id (M1 review, E)"
    );
    assert!(hash.verify("hunter2").expect("verify"));
    // Same name in another case: no rename, password still set.
    foxden_auth::update_first_user(&database, Some("ERIN"), Some("other"))
        .await
        .expect("update");
    assert_eq!(
        database
            .users()
            .first()
            .await
            .expect("q")
            .expect("u")
            .username,
        "Erin"
    );
}
