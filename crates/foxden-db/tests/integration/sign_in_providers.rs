//! External sign-in providers and linked identities (ADR 0063).

use foxden_db::Database;
use foxden_db::SignInProviderSettings;
use foxden_db::Unlinking;
use serde_json::json;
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

fn settings(name: &str) -> SignInProviderSettings {
    SignInProviderSettings {
        kind: "Ldap".to_owned(),
        name: name.to_owned(),
        enabled: true,
        settings: json!({"Url": "ldaps://dir.example"}),
        secret: Some("bind-password".to_owned()),
    }
}

#[foxden_test_database::test]
async fn providers_are_kept_and_secrets_stay_out_of_debug(pool: PgPool) {
    let database = Database::from_pool(pool).await.expect("database");
    let providers = database.sign_in_providers();
    let first = providers
        .create(&settings("Office"))
        .await
        .expect("created");
    providers.create(&settings("Lab")).await.expect("created");
    let listed = providers.list().await.expect("listed");
    let names: Vec<&str> = listed
        .iter()
        .map(|provider| provider.name.as_str())
        .collect();
    assert_eq!(names, ["Office", "Lab"], "oldest first");
    assert!(!format!("{first:?}").contains("bind-password"), "{first:?}");
    let mut changed = settings("Office");
    changed.kind = "Oidc".to_owned();
    changed.secret = None;
    let updated = providers
        .update(first.id, &changed)
        .await
        .expect("updated")
        .expect("exists");
    assert_eq!(updated.kind, "Ldap", "the kind is fixed");
    assert_eq!(updated.secret, None);
    assert!(providers.delete(first.id).await.expect("deleted"));
    assert!(!providers.delete(first.id).await.expect("deleted"), "gone");
    assert!(providers.get(first.id).await.expect("read").is_none());
}

#[foxden_test_database::test]
async fn an_identity_links_one_user_per_provider(pool: PgPool) {
    let ana = user(&pool, "ana").await;
    let ben = user(&pool, "ben").await;
    let database = Database::from_pool(pool).await.expect("database");
    let providers = database.sign_in_providers();
    let office = providers
        .create(&settings("Office"))
        .await
        .expect("created")
        .id;
    let lab = providers
        .create(&settings("Lab"))
        .await
        .expect("created")
        .id;
    assert!(providers.link(office, "uuid-a", ana).await.expect("linked"));
    assert!(
        !providers.link(office, "uuid-a", ben).await.expect("ran"),
        "subject taken"
    );
    assert!(
        !providers.link(office, "uuid-b", ana).await.expect("ran"),
        "ana has one here"
    );
    assert!(
        providers.link(lab, "uuid-a", ben).await.expect("linked"),
        "another provider"
    );
    assert_eq!(
        providers.linked_user(office, "uuid-a").await.expect("read"),
        Some(ana)
    );
    assert_eq!(
        providers.linked_user(office, "uuid-b").await.expect("read"),
        None
    );
    let identities = providers.identities_of(ben).await.expect("read");
    assert_eq!(identities.len(), 1);
    assert_eq!(identities[0].provider_id, lab);
    assert_eq!(identities[0].provider_name, "Lab");
    let unlinking = Unlinking {
        provider_id: office,
        user_id: ana,
        default_provider: "Default",
        password_hash: "$PBKDF2-SHA512$iterations=1$00$00",
    };
    assert!(providers.unlink_user(&unlinking).await.expect("unlinked"));
    assert!(
        !providers.unlink_user(&unlinking).await.expect("ran"),
        "already"
    );
    assert!(providers.delete(lab).await.expect("deleted"));
    assert!(
        providers.identities_of(ben).await.expect("read").is_empty(),
        "removed with it"
    );
}
