//! P19.3b: signing in by name and password through an LDAP provider
//! (ADR 0063).

use chrono::NaiveDate;
use chrono::Utc;
use foxden_auth::LoginContext;
use foxden_auth::LoginError;
use foxden_db::Database;
use foxden_db::SignInProviderSettings;
use foxden_test_ldap::Directory;
use foxden_test_ldap::Entry;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

const DEFAULT: &str = "Jellyfin.Server.Implementations.Users.DefaultAuthenticationProvider";

async fn add_user(pool: &PgPool, name: &str, provider: &str) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, username, authentication_provider_id, password_reset_provider_id,
                            login_attempts_before_lockout)
         VALUES ($1, $2, $3, 'Default', 3)",
    )
    .bind(id)
    .bind(name)
    .bind(provider)
    .execute(pool)
    .await
    .expect("user");
    id
}

fn context() -> LoginContext {
    LoginContext {
        is_local: true,
        now: Utc::now(),
        local_now: NaiveDate::from_ymd_opt(2026, 11, 16)
            .and_then(|date| date.and_hms_opt(10, 0, 0))
            .expect("date"),
        new_session: true,
    }
}

fn person(uid: &str, password: &str, subject: &str) -> Entry {
    Entry::new(
        &format!("uid={uid},ou=people,dc=example"),
        password,
        &[("uid", uid), ("entryUUID", subject)],
    )
}

/// A directory with gina, dirk and erin, and an enabled provider for it.
async fn provider(database: &Database) -> Uuid {
    let served = Directory {
        entries: vec![
            person("gina", "gina-pw", "s-gina"),
            person("dirk", "dirk-pw", "s-dirk"),
            person("erin", "erin-dir-pw", "s-erin"),
        ],
        anonymous_search: true,
        ..Directory::default()
    }
    .serve()
    .await;
    let settings = json!({"Url": served.url, "AllowPlaintext": true, "BaseDn": "dc=example"});
    let provider = SignInProviderSettings {
        kind: "Ldap".to_owned(),
        name: "Directory".to_owned(),
        enabled: true,
        settings,
        secret: None,
    };
    database
        .sign_in_providers()
        .create(&provider)
        .await
        .expect("provider")
        .id
}

async fn log_in(database: &Database, name: &str, password: &str) -> Result<Uuid, LoginError> {
    foxden_auth::authenticate_by_name(database, name, password, context())
        .await
        .map(|user| user.id)
}

#[foxden_test_database::test]
async fn a_user_given_the_provider_is_linked_at_the_first_sign_in(pool: PgPool) {
    let database = Database::from_pool(pool.clone()).await.expect("database");
    let provider = provider(&database).await;
    let gina = add_user(
        &pool,
        "gina",
        &foxden_auth::authentication_provider_id(provider),
    )
    .await;
    assert!(matches!(
        log_in(&database, "gina", "wrong").await,
        Err(LoginError::InvalidCredentials)
    ));
    assert_eq!(
        log_in(&database, "gina", "gina-pw")
            .await
            .expect("signed in"),
        gina
    );
    let linked = database
        .sign_in_providers()
        .linked_user(provider, "s-gina")
        .await;
    assert_eq!(
        linked.expect("read"),
        Some(gina),
        "linked by the permanent id"
    );
    assert_eq!(
        log_in(&database, "GINA", "gina-pw").await.expect("again"),
        gina
    );
    assert!(
        log_in(&database, "gina", "").await.is_err(),
        "an empty password is never an unauthenticated bind"
    );
}

#[foxden_test_database::test]
async fn a_directory_name_signs_in_its_linked_user_only(pool: PgPool) {
    let database = Database::from_pool(pool.clone()).await.expect("database");
    let provider = provider(&database).await;
    let assigned = foxden_auth::authentication_provider_id(provider);
    let dad = add_user(&pool, "Dad", &assigned).await;
    let providers = database.sign_in_providers();
    assert!(
        providers
            .link(provider, "s-dirk", dad)
            .await
            .expect("linked")
    );
    assert_eq!(
        log_in(&database, "dirk", "dirk-pw").await.expect("as Dad"),
        dad,
        "the directory's name finds the linked user"
    );
    assert!(
        matches!(
            log_in(&database, "gina", "gina-pw").await,
            Err(LoginError::InvalidCredentials)
        ),
        "vouched for but linked to nobody (and no new users)"
    );
    sqlx::query("UPDATE users SET authentication_provider_id = $2 WHERE id = $1")
        .bind(dad)
        .bind(DEFAULT)
        .execute(&pool)
        .await
        .expect("back to a password");
    assert!(
        log_in(&database, "dirk", "dirk-pw").await.is_err(),
        "Dad uses a local password now"
    );
}

#[foxden_test_database::test]
async fn a_local_user_is_never_looked_up_in_the_directory(pool: PgPool) {
    let database = Database::from_pool(pool.clone()).await.expect("database");
    let provider = provider(&database).await;
    let erin = add_user(&pool, "erin", DEFAULT).await;
    assert!(
        log_in(&database, "erin", "erin-dir-pw").await.is_err(),
        "the local password decides"
    );
    assert_eq!(
        log_in(&database, "erin", "")
            .await
            .expect("local, no password"),
        erin
    );
    let gina = add_user(
        &pool,
        "gina",
        &foxden_auth::authentication_provider_id(provider),
    )
    .await;
    let disabled = database
        .sign_in_providers()
        .get(provider)
        .await
        .expect("read")
        .expect("there");
    let settings = SignInProviderSettings {
        kind: disabled.kind,
        name: disabled.name,
        enabled: false,
        settings: disabled.settings,
        secret: None,
    };
    database
        .sign_in_providers()
        .update(provider, &settings)
        .await
        .expect("disabled");
    assert!(
        log_in(&database, "gina", "gina-pw").await.is_err(),
        "a disabled provider refuses"
    );
    let attempts: i32 =
        sqlx::query_scalar("SELECT invalid_login_attempt_count FROM users WHERE id = $1")
            .bind(gina)
            .fetch_one(&pool)
            .await
            .expect("count");
    assert_eq!(attempts, 1, "a refusal counts as a failed attempt");
}

async fn attempts(pool: &PgPool, user: Uuid) -> i32 {
    sqlx::query_scalar("SELECT invalid_login_attempt_count FROM users WHERE id = $1")
        .bind(user)
        .fetch_one(pool)
        .await
        .expect("count")
}

async fn add_provider(
    database: &Database,
    name: &str,
    settings: serde_json::Value,
    secret: Option<&str>,
) -> Uuid {
    let provider = SignInProviderSettings {
        kind: "Ldap".to_owned(),
        name: name.to_owned(),
        enabled: true,
        settings,
        secret: secret.map(str::to_owned),
    };
    database
        .sign_in_providers()
        .create(&provider)
        .await
        .expect("provider")
        .id
}

#[foxden_test_database::test]
async fn an_outage_or_a_link_to_sort_out_is_not_a_failed_attempt(pool: PgPool) {
    let database = Database::from_pool(pool.clone()).await.expect("database");
    let down = json!({"Url": "ldap://127.0.0.1:1", "AllowPlaintext": true, "BaseDn": "dc=example"});
    let down = add_provider(&database, "Down", down, None).await;
    let gina = add_user(
        &pool,
        "gina",
        &foxden_auth::authentication_provider_id(down),
    )
    .await;
    for _ in 0..4 {
        assert!(log_in(&database, "gina", "gina-pw").await.is_err());
    }
    assert_eq!(attempts(&pool, gina).await, 0, "the directory was down");

    let provider = provider(&database).await;
    let assigned = foxden_auth::authentication_provider_id(provider);
    let other = add_user(&pool, "other", &assigned).await;
    assert!(
        database
            .sign_in_providers()
            .link(provider, "s-dirk", other)
            .await
            .expect("linked")
    );
    let dirk = add_user(&pool, "dirk", &assigned).await;
    assert!(
        log_in(&database, "dirk", "dirk-pw").await.is_err(),
        "the entry is someone else's"
    );
    assert_eq!(
        attempts(&pool, dirk).await,
        0,
        "an administrator's to sort out"
    );
}

#[foxden_test_database::test]
async fn only_an_entry_of_the_users_own_name_is_linked(pool: PgPool) {
    let database = Database::from_pool(pool.clone()).await.expect("database");
    let served = Directory {
        entries: vec![Entry::new(
            "uid=gina,ou=people,dc=example",
            "gina-pw",
            &[
                ("uid", "gina"),
                ("entryUUID", "s-gina"),
                ("description", "boss"),
            ],
        )],
        anonymous_search: true,
        ..Directory::default()
    }
    .serve()
    .await;
    let filter = "(|(uid={username})(description={username}))";
    let settings = json!({"Url": served.url, "AllowPlaintext": true, "BaseDn": "dc=example", "UserFilter": filter});
    let provider = add_provider(&database, "Loose", settings, None).await;
    add_user(
        &pool,
        "boss",
        &foxden_auth::authentication_provider_id(provider),
    )
    .await;
    assert!(
        log_in(&database, "boss", "gina-pw").await.is_err(),
        "gina's entry is not boss"
    );
    let linked = database
        .sign_in_providers()
        .linked_user(provider, "s-gina")
        .await;
    assert_eq!(linked.expect("read"), None, "nothing linked");
}

#[foxden_test_database::test]
async fn providers_are_asked_in_turn_with_their_search_accounts(pool: PgPool) {
    let database = Database::from_pool(pool.clone()).await.expect("database");
    let empty = Directory {
        anonymous_search: true,
        ..Directory::default()
    }
    .serve()
    .await;
    let first = json!({"Url": empty.url, "AllowPlaintext": true, "BaseDn": "dc=example"});
    add_provider(&database, "Empty", first, None).await;
    let searcher = "cn=search,dc=example";
    let served = Directory {
        entries: vec![
            Entry::new(searcher, "search-pw", &[]),
            person("dirk", "dirk-pw", "s-dirk"),
        ],
        anonymous_search: false,
        ..Directory::default()
    }
    .serve()
    .await;
    let second = json!({"Url": served.url, "AllowPlaintext": true, "BaseDn": "dc=example", "BindDn": searcher});
    let second = add_provider(&database, "Staff", second, Some("search-pw")).await;
    let dad = add_user(
        &pool,
        "Dad",
        &foxden_auth::authentication_provider_id(second),
    )
    .await;
    assert!(
        database
            .sign_in_providers()
            .link(second, "s-dirk", dad)
            .await
            .expect("linked")
    );
    assert_eq!(
        log_in(&database, "dirk", "dirk-pw")
            .await
            .expect("the second knows dirk"),
        dad
    );
}

async fn is_administrator(pool: &PgPool, user: Uuid) -> bool {
    sqlx::query_scalar("SELECT is_administrator FROM users WHERE id = $1")
        .bind(user)
        .fetch_one(pool)
        .await
        .expect("flag")
}

/// A directory where gina is in the administrators' group and dirk is
/// not, with mail addresses as a second way to sign in.
async fn making_provider(database: &Database) -> Uuid {
    let admins = "cn=admins,ou=groups,dc=example";
    let served = Directory {
        entries: vec![
            Entry::new(
                "uid=gina,ou=people,dc=example",
                "gina-pw",
                &[
                    ("uid", "gina"),
                    ("entryUUID", "s-gina"),
                    ("memberOf", admins),
                ],
            ),
            Entry::new(
                "uid=dirk,ou=people,dc=example",
                "dirk-pw",
                &[
                    ("uid", "dirk"),
                    ("entryUUID", "s-dirk"),
                    ("mail", "dirk@example"),
                ],
            ),
        ],
        anonymous_search: true,
        ..Directory::default()
    }
    .serve()
    .await;
    let settings = json!({
        "Url": served.url,
        "AllowPlaintext": true,
        "BaseDn": "dc=example",
        "UserFilter": "(|(uid={username})(mail={username}))",
        "CreateUsers": true,
        "AdminGroup": admins,
    });
    add_provider(database, "Making", settings, None).await
}

#[foxden_test_database::test]
async fn a_provider_may_make_accounts_and_administrators(pool: PgPool) {
    let database = Database::from_pool(pool.clone()).await.expect("database");
    let provider = making_provider(&database).await;
    let first = foxden_auth::sign_in_by_name(&database, "gina", "gina-pw", context())
        .await
        .expect("made");
    assert!(first.created);
    assert_eq!(first.user.username, "gina");
    assert_eq!(
        first.user.authentication_provider_id,
        foxden_auth::authentication_provider_id(provider),
        "signs in through the provider"
    );
    assert!(
        is_administrator(&pool, first.user.id).await,
        "in the administrators' group"
    );
    let linked = database
        .sign_in_providers()
        .linked_user(provider, "s-gina")
        .await;
    assert_eq!(linked.expect("read"), Some(first.user.id));
    let again = foxden_auth::sign_in_by_name(&database, "gina", "gina-pw", context())
        .await
        .expect("again");
    assert_eq!((again.user.id, again.created), (first.user.id, false));
    assert!(
        log_in(&database, "gina", "wrong").await.is_err(),
        "the directory still checks"
    );

    let dirk = foxden_auth::sign_in_by_name(&database, "dirk@example", "dirk-pw", context())
        .await
        .expect("made");
    assert_eq!(
        dirk.user.username, "dirk",
        "named as the directory names him"
    );
    assert!(!is_administrator(&pool, dirk.user.id).await);
}

#[foxden_test_database::test]
async fn a_taken_name_is_not_made_and_the_group_decides_administration(pool: PgPool) {
    let database = Database::from_pool(pool.clone()).await.expect("database");
    let provider = making_provider(&database).await;
    let local_dirk = add_user(&pool, "dirk", DEFAULT).await;
    assert!(
        log_in(&database, "dirk@example", "dirk-pw").await.is_err(),
        "a local dirk exists: an administrator links them"
    );
    let linked = database
        .sign_in_providers()
        .linked_user(provider, "s-dirk")
        .await;
    assert_eq!(linked.expect("read"), None);
    assert!(!is_administrator(&pool, local_dirk).await);

    // Gina is an administrator by the directory; an administrator made
    // her one too, and another stays, so leaving the group demotes her.
    let keeper = add_user(&pool, "keeper", DEFAULT).await;
    sqlx::query("UPDATE users SET is_administrator = true WHERE id = $1")
        .bind(keeper)
        .execute(&pool)
        .await
        .expect("admin");
    let assigned = foxden_auth::authentication_provider_id(provider);
    let dad = add_user(&pool, "Dad", &assigned).await;
    sqlx::query("UPDATE users SET is_administrator = true WHERE id = $1")
        .bind(dad)
        .execute(&pool)
        .await
        .expect("admin");
    assert!(
        database
            .sign_in_providers()
            .link(provider, "s-dirk", dad)
            .await
            .expect("linked")
    );
    assert!(
        log_in(&database, "dirk", "dirk-pw").await.is_err(),
        "the local dirk's password decides for dirk"
    );
    assert_eq!(
        log_in(&database, "dirk@example", "dirk-pw")
            .await
            .expect("Dad"),
        dad
    );
    assert!(
        !is_administrator(&pool, dad).await,
        "not in the group: demoted"
    );
}

#[foxden_test_database::test]
async fn two_first_sign_ins_at_once_make_one_user(pool: PgPool) {
    let database = Database::from_pool(pool.clone()).await.expect("database");
    making_provider(&database).await;
    let (first, second) = tokio::join!(
        foxden_auth::sign_in_by_name(&database, "dirk", "dirk-pw", context()),
        foxden_auth::sign_in_by_name(&database, "dirk@example", "dirk-pw", context()),
    );
    let (first, second) = (first.expect("first"), second.expect("second"));
    assert_eq!(first.user.id, second.user.id, "the same user");
    assert!(first.created != second.created, "made once");
    let users: i64 = sqlx::query_scalar("SELECT count(*) FROM users WHERE username = 'dirk'")
        .fetch_one(&pool)
        .await
        .expect("count");
    assert_eq!(users, 1);
}

#[foxden_test_database::test]
async fn the_group_promotes_but_never_demotes_the_last_administrator(pool: PgPool) {
    let database = Database::from_pool(pool.clone()).await.expect("database");
    let provider = making_provider(&database).await;
    let assigned = foxden_auth::authentication_provider_id(provider);
    let gina = add_user(&pool, "gina", &assigned).await;
    let dirk = add_user(&pool, "dirk", &assigned).await;
    assert_eq!(
        log_in(&database, "gina", "gina-pw").await.expect("gina"),
        gina
    );
    assert!(
        is_administrator(&pool, gina).await,
        "in the group: promoted"
    );
    let granted: bool = sqlx::query_scalar(
        "SELECT enable_content_deletion AND enable_remote_control_of_other_users FROM users WHERE id = $1",
    )
    .bind(gina)
    .fetch_one(&pool)
    .await
    .expect("read");
    assert!(granted, "with an administrator's other rights");
    sqlx::query("UPDATE users SET is_administrator = true WHERE id = $1")
        .bind(dirk)
        .execute(&pool)
        .await
        .expect("admin");
    sqlx::query("UPDATE users SET is_administrator = false WHERE id = $1")
        .bind(gina)
        .execute(&pool)
        .await
        .expect("not admin");
    assert_eq!(
        log_in(&database, "dirk", "dirk-pw").await.expect("dirk"),
        dirk
    );
    assert!(
        is_administrator(&pool, dirk).await,
        "the last administrator stays one"
    );
}

#[foxden_test_database::test]
async fn accounts_are_made_only_when_asked_and_with_a_valid_name(pool: PgPool) {
    let database = Database::from_pool(pool.clone()).await.expect("database");
    let served = Directory {
        entries: vec![
            person("dirk", "dirk-pw", "s-dirk"),
            Entry::new(
                "uid=bad,dc=example",
                "bad-pw",
                &[("uid", "bad/name"), ("entryUUID", "s-bad"), ("mail", "bad")],
            ),
        ],
        anonymous_search: true,
        ..Directory::default()
    }
    .serve()
    .await;
    let mut settings = json!({
        "Url": served.url,
        "AllowPlaintext": true,
        "BaseDn": "dc=example",
        "UserFilter": "(|(uid={username})(mail={username}))",
    });
    let provider = add_provider(&database, "Plain", settings.clone(), None).await;
    assert!(
        log_in(&database, "dirk", "dirk-pw").await.is_err(),
        "CreateUsers is off"
    );
    settings["CreateUsers"] = json!(true);
    let update = SignInProviderSettings {
        kind: "Ldap".to_owned(),
        name: "Plain".to_owned(),
        enabled: true,
        settings,
        secret: None,
    };
    database
        .sign_in_providers()
        .update(provider, &update)
        .await
        .expect("update");
    assert!(
        log_in(&database, "bad", "bad-pw").await.is_err(),
        "not a valid user name"
    );
    assert!(
        log_in(&database, "dirk", "dirk-pw").await.is_ok(),
        "now made"
    );
}
