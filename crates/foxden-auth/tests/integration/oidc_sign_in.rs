//! P19.3f: signing in through an OpenID Connect provider (ADR 0063),
//! against the in-process provider of `foxden-test-oidc`.

use std::net::IpAddr;
use std::net::Ipv4Addr;

use chrono::NaiveDate;
use chrono::Utc;
use foxden_auth::LoginContext;
use foxden_auth::OidcCallback;
use foxden_auth::OidcClient;
use foxden_auth::OidcError;
use foxden_auth::OidcOutcome;
use foxden_auth::OidcPurpose;
use foxden_auth::OidcSignInError;
use foxden_auth::OidcSignedIn;
use foxden_db::Database;
use foxden_db::OwnUnlinking;
use foxden_db::SignInProviderSettings;
use foxden_test_oidc::IdentityProvider;
use foxden_test_oidc::Served;
use foxden_test_oidc::Signing;
use foxden_test_oidc::Tamper;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;
use url::Url;
use uuid::Uuid;

/// The browser's address.
const BROWSER: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
const CALLBACK: &str = "http://127.0.0.1:8096/foxden/AuthProviders/Oidc/Callback";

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

async fn identity_provider(signing: Signing, tamper: Tamper, userinfo_only: &[&str]) -> Served {
    IdentityProvider {
        client_id: "jellyfin".to_owned(),
        client_secret: "client-secret".to_owned(),
        signing,
        tamper,
        userinfo_only: userinfo_only
            .iter()
            .map(|claim| (*claim).to_owned())
            .collect(),
    }
    .serve()
    .await
}

async fn add_provider(database: &Database, served: &Served, extra: Value) -> Uuid {
    let mut settings = json!({"Issuer": served.issuer, "ClientId": "jellyfin", "RedirectUri": CALLBACK, "Scopes": ["openid", "profile", "groups"]});
    if let (Some(settings), Some(extra)) = (settings.as_object_mut(), extra.as_object()) {
        settings.extend(extra.clone());
    }
    let provider = SignInProviderSettings {
        kind: "Oidc".to_owned(),
        name: "Sso".to_owned(),
        enabled: true,
        settings,
        secret: Some("client-secret".to_owned()),
    };
    database
        .sign_in_providers()
        .create(&provider)
        .await
        .expect("provider")
        .id
}

/// A sign-in begun and approved at the provider: the callback's
/// `state` and `code`, and the browser's binding secret.
struct Approved {
    state: String,
    code: String,
    binding: String,
}

impl Approved {
    fn callback(&self) -> OidcCallback<'_> {
        OidcCallback {
            state: &self.state,
            code: &self.code,
            issuer: None,
            binding: &self.binding,
        }
    }
}

async fn approved(
    database: &Database,
    client: &OidcClient,
    served: &Served,
    provider: Uuid,
) -> Result<Approved, OidcSignInError> {
    approved_for(database, client, served, provider, OidcPurpose::SignIn).await
}

async fn approved_for(
    database: &Database,
    client: &OidcClient,
    served: &Served,
    provider: Uuid,
    purpose: OidcPurpose,
) -> Result<Approved, OidcSignInError> {
    let started =
        foxden_auth::start_oidc_sign_in(database, client, provider, BROWSER, purpose, "/web/home")
            .await?;
    let back = Url::parse(&served.approve(&started.url).expect("approved")).expect("callback");
    assert!(back.as_str().starts_with(CALLBACK), "{back}");
    let answer = |name: &str| {
        back.query_pairs()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
            .unwrap_or_default()
    };
    Ok(Approved {
        state: answer("state"),
        code: answer("code"),
        binding: started.binding,
    })
}

/// One sign-in from start to finish, approved at the provider.
async fn sign_in(
    database: &Database,
    client: &OidcClient,
    served: &Served,
    provider: Uuid,
) -> Result<OidcSignedIn, OidcSignInError> {
    let approved = approved(database, client, served, provider).await?;
    match foxden_auth::finish_oidc_sign_in(database, client, approved.callback(), None, context())
        .await?
    {
        OidcOutcome::SignedIn(signed_in) => Ok(*signed_in),
        OidcOutcome::Linked(linked) => panic!("a sign-in, not {linked:?}"),
    }
}

async fn is_administrator(pool: &PgPool, user: Uuid) -> bool {
    sqlx::query_scalar("SELECT is_administrator FROM users WHERE id = $1")
        .bind(user)
        .fetch_one(pool)
        .await
        .expect("flag")
}

#[foxden_test_database::test]
async fn a_person_signs_in_and_is_made_a_user(pool: PgPool) {
    let database = Database::from_pool(pool.clone()).await.expect("database");
    let client = OidcClient::new().expect("client");
    let served = identity_provider(Signing::Rs256, Tamper::Nothing, &[]).await;
    let extra = json!({"CreateUsers": true, "AdminGroup": "jellyfin-admins"});
    let provider = add_provider(&database, &served, extra).await;
    served.sign_in_as(
        "s-gina",
        &json!({"preferred_username": "gina", "groups": ["jellyfin-admins"]}),
    );
    let first = sign_in(&database, &client, &served, provider)
        .await
        .expect("signed in");
    assert!(first.signed_in.created);
    assert_eq!(first.signed_in.user.username, "gina");
    assert_eq!(first.return_to, "/web/home");
    assert_eq!(
        first.signed_in.user.authentication_provider_id,
        foxden_auth::authentication_provider_id(provider)
    );
    assert!(
        is_administrator(&pool, first.signed_in.user.id).await,
        "in the administrators' group"
    );
    let linked = database
        .sign_in_providers()
        .linked_user(provider, "s-gina")
        .await;
    assert_eq!(
        linked.expect("read"),
        Some(first.signed_in.user.id),
        "linked by sub"
    );

    // Out of the group: demoted at the next sign-in (another administrator stays).
    sqlx::query("UPDATE users SET is_administrator = true WHERE id <> $1")
        .bind(first.signed_in.user.id)
        .execute(&pool)
        .await
        .expect("others");
    sqlx::query(
        "INSERT INTO users (id, username, authentication_provider_id, password_reset_provider_id, is_administrator)
         VALUES ($1, 'keeper', 'x', 'Default', true)",
    )
    .bind(Uuid::new_v4())
    .execute(&pool)
    .await
    .expect("keeper");
    served.sign_in_as(
        "s-gina",
        &json!({"preferred_username": "gina-renamed", "groups": []}),
    );
    let again = sign_in(&database, &client, &served, provider)
        .await
        .expect("again");
    assert_eq!(
        (again.signed_in.user.id, again.signed_in.created),
        (first.signed_in.user.id, false)
    );
    assert!(!is_administrator(&pool, first.signed_in.user.id).await);
}

#[foxden_test_database::test]
async fn es256_and_claims_from_userinfo(pool: PgPool) {
    let database = Database::from_pool(pool.clone()).await.expect("database");
    let client = OidcClient::new().expect("client");
    let served = identity_provider(
        Signing::Es256,
        Tamper::Nothing,
        &["preferred_username", "groups"],
    )
    .await;
    let provider = add_provider(
        &database,
        &served,
        json!({"CreateUsers": true, "AllowedGroup": "media"}),
    )
    .await;
    served.sign_in_as(
        "s-dirk",
        &json!({"preferred_username": "dirk", "groups": ["media"]}),
    );
    let signed_in = sign_in(&database, &client, &served, provider)
        .await
        .expect("signed in");
    assert_eq!(
        signed_in.signed_in.user.username, "dirk",
        "the name from userinfo"
    );
    served.sign_in_as(
        "s-erin",
        &json!({"preferred_username": "erin", "groups": ["other"]}),
    );
    let outsider = sign_in(&database, &client, &served, provider).await;
    assert!(
        matches!(outsider, Err(OidcSignInError::NotAllowed(_))),
        "{outsider:?}"
    );
}

#[foxden_test_database::test]
async fn spoiled_tokens_are_refused(pool: PgPool) {
    let database = Database::from_pool(pool.clone()).await.expect("database");
    let client = OidcClient::new().expect("client");
    for (tamper, reason) in [
        (
            Tamper::Audience("someone-else".to_owned()),
            "another client",
        ),
        (
            Tamper::Issuer("https://evil.example".to_owned()),
            "another issuer",
        ),
        (Tamper::Nonce("replayed".to_owned()), "nonce"),
        (Tamper::Expired, "expired"),
        (Tamper::Unsigned, "algorithm none"),
        (Tamper::OtherKey, "signature"),
    ] {
        let served = identity_provider(Signing::Rs256, tamper.clone(), &[]).await;
        let provider = add_provider(&database, &served, json!({"CreateUsers": true})).await;
        served.sign_in_as("s-mal", &json!({"preferred_username": "mal"}));
        let refused = sign_in(&database, &client, &served, provider).await;
        match refused {
            Err(OidcSignInError::Oidc(OidcError::Refused(why))) => {
                assert!(why.contains(reason), "{tamper:?}: {why}");
            }
            other => panic!("{tamper:?}: {other:?}"),
        }
    }
    let users: i64 = sqlx::query_scalar("SELECT count(*) FROM users WHERE username = 'mal'")
        .fetch_one(&pool)
        .await
        .expect("count");
    assert_eq!(users, 0, "nobody was made");
}

#[foxden_test_database::test]
async fn names_never_link_existing_users(pool: PgPool) {
    let database = Database::from_pool(pool.clone()).await.expect("database");
    let client = OidcClient::new().expect("client");
    let served = identity_provider(Signing::Rs256, Tamper::Nothing, &[]).await;
    let provider = add_provider(&database, &served, json!({})).await;
    served.sign_in_as("s-ana", &json!({"preferred_username": "ana"}));
    let nobody = sign_in(&database, &client, &served, provider).await;
    assert!(
        matches!(nobody, Err(OidcSignInError::NoUser(_))),
        "{nobody:?}"
    );

    // Not even a user an administrator gave the provider (the claim may
    // be the person's to change): the administrator links by subject.
    let ana = Uuid::new_v4();
    let reference = foxden_auth::authentication_provider_id(provider);
    sqlx::query(
        "INSERT INTO users (id, username, authentication_provider_id, password_reset_provider_id)
         VALUES ($1, 'ana', $2, 'Default')",
    )
    .bind(ana)
    .bind(&reference)
    .execute(&pool)
    .await
    .expect("user");
    let unlinked = sign_in(&database, &client, &served, provider).await;
    assert!(
        matches!(unlinked, Err(OidcSignInError::NoUser(_))),
        "{unlinked:?}"
    );
    let providers = database.sign_in_providers();
    providers
        .link_user(provider, "s-ana", ana, &reference)
        .await
        .expect("linked");
    let signed_in = sign_in(&database, &client, &served, provider)
        .await
        .expect("signed in");
    assert_eq!(signed_in.signed_in.user.id, ana);

    // A provider that makes accounts does not take a name in use either.
    let makes = SignInProviderSettings {
        kind: "Oidc".to_owned(),
        name: "Sso".to_owned(),
        enabled: true,
        settings: json!({"Issuer": served.issuer, "ClientId": "jellyfin", "RedirectUri": CALLBACK, "CreateUsers": true}),
        secret: Some("client-secret".to_owned()),
    };
    providers.update(provider, &makes).await.expect("updated");
    served.sign_in_as("s-impostor", &json!({"preferred_username": "ana"}));
    let impostor = sign_in(&database, &client, &served, provider).await;
    assert!(
        matches!(impostor, Err(OidcSignInError::NoUser(_))),
        "{impostor:?}"
    );
}

#[foxden_test_database::test]
async fn a_sign_in_ends_once_in_its_own_browser(pool: PgPool) {
    let database = Database::from_pool(pool.clone()).await.expect("database");
    let client = OidcClient::new().expect("client");
    let served = identity_provider(Signing::Rs256, Tamper::Nothing, &[]).await;
    let provider = add_provider(&database, &served, json!({"CreateUsers": true})).await;
    served.sign_in_as("s-gina", &json!({"preferred_username": "gina"}));
    let finish =
        |callback| foxden_auth::finish_oidc_sign_in(&database, &client, callback, None, context());

    let first = approved(&database, &client, &served, provider)
        .await
        .expect("approved");
    let made_up = finish(OidcCallback {
        state: "made-up",
        ..first.callback()
    })
    .await;
    assert!(
        matches!(made_up, Err(OidcSignInError::Oidc(OidcError::UnknownState))),
        "{made_up:?}"
    );
    // A callback address carried to another browser (login CSRF).
    let elsewhere = finish(OidcCallback {
        binding: "other",
        ..first.callback()
    })
    .await;
    assert!(
        matches!(elsewhere, Err(OidcSignInError::Oidc(OidcError::Refused(_)))),
        "{elsewhere:?}"
    );

    let second = approved(&database, &client, &served, provider)
        .await
        .expect("approved");
    let other_issuer = Some("https://other.example");
    let mixed_up = finish(OidcCallback {
        issuer: other_issuer,
        ..second.callback()
    })
    .await;
    assert!(
        matches!(mixed_up, Err(OidcSignInError::Oidc(OidcError::Refused(_)))),
        "{mixed_up:?}"
    );

    let third = approved(&database, &client, &served, provider)
        .await
        .expect("approved");
    let issuer = Some(served.issuer.as_str());
    finish(OidcCallback {
        issuer,
        ..third.callback()
    })
    .await
    .expect("signed in");
    let replayed = finish(third.callback()).await;
    assert!(
        matches!(
            replayed,
            Err(OidcSignInError::Oidc(OidcError::UnknownState))
        ),
        "{replayed:?}"
    );
}

#[foxden_test_database::test]
async fn a_wrong_secret_or_a_disabled_provider_is_refused(pool: PgPool) {
    let database = Database::from_pool(pool.clone()).await.expect("database");
    let client = OidcClient::new().expect("client");
    let served = identity_provider(Signing::Rs256, Tamper::Nothing, &[]).await;
    let provider = add_provider(&database, &served, json!({"CreateUsers": true})).await;
    served.sign_in_as("s-gina", &json!({"preferred_username": "gina"}));
    let wrong_secret = SignInProviderSettings {
        kind: "Oidc".to_owned(),
        name: "Sso".to_owned(),
        enabled: true,
        settings: json!({"Issuer": served.issuer, "ClientId": "jellyfin", "RedirectUri": CALLBACK}),
        secret: Some("not-the-secret".to_owned()),
    };
    let providers = database.sign_in_providers();
    providers
        .update(provider, &wrong_secret)
        .await
        .expect("updated");
    let refused = sign_in(&database, &client, &served, provider).await;
    assert!(
        matches!(refused, Err(OidcSignInError::Oidc(OidcError::Refused(_)))),
        "{refused:?}"
    );
    let disabled = SignInProviderSettings {
        enabled: false,
        ..wrong_secret
    };
    providers
        .update(provider, &disabled)
        .await
        .expect("updated");
    let started = foxden_auth::start_oidc_sign_in(
        &database,
        &client,
        provider,
        BROWSER,
        OidcPurpose::SignIn,
        "",
    )
    .await;
    assert!(
        matches!(started, Err(OidcSignInError::NoProvider)),
        "{started:?}"
    );
}

#[foxden_test_database::test]
async fn a_user_links_their_own_account_and_keeps_their_password(pool: PgPool) {
    let database = Database::from_pool(pool.clone()).await.expect("database");
    let client = OidcClient::new().expect("client");
    let served = identity_provider(Signing::Rs256, Tamper::Nothing, &[]).await;
    let provider = add_provider(&database, &served, json!({})).await;
    let [ana, ben] = [Uuid::new_v4(), Uuid::new_v4()];
    for (id, name) in [(ana, "ana"), (ben, "ben")] {
        sqlx::query(
            "INSERT INTO users (id, username, password_hash, authentication_provider_id, password_reset_provider_id)
             VALUES ($1, $2, 'hash', $3, 'Default')",
        )
        .bind(id)
        .bind(name)
        .bind(foxden_auth::DEFAULT_AUTHENTICATION_PROVIDER)
        .execute(&pool)
        .await
        .expect("user");
    }
    served.sign_in_as("s-ana", &json!({"preferred_username": "someone-else"}));
    let link = OidcPurpose::Link(ana);

    // Finished by someone else (a callback carried to ben's session).
    let carried = approved_for(&database, &client, &served, provider, link)
        .await
        .expect("approved");
    let finished = foxden_auth::finish_oidc_sign_in(
        &database,
        &client,
        carried.callback(),
        Some(ben),
        context(),
    )
    .await;
    assert!(
        matches!(finished, Err(OidcSignInError::OtherUser)),
        "{finished:?}"
    );

    let own = approved_for(&database, &client, &served, provider, link)
        .await
        .expect("approved");
    let finished =
        foxden_auth::finish_oidc_sign_in(&database, &client, own.callback(), Some(ana), context())
            .await;
    let Ok(OidcOutcome::Linked(linked)) = finished else {
        panic!("{finished:?}");
    };
    assert_eq!(
        (linked.user_id, linked.return_to.as_str()),
        (ana, "/web/home")
    );

    // The link alone signs her in; her password stays hers.
    let signed_in = sign_in(&database, &client, &served, provider)
        .await
        .expect("signed in");
    assert_eq!(signed_in.signed_in.user.id, ana);
    let kept: (String, Option<String>) =
        sqlx::query_as("SELECT authentication_provider_id, password_hash FROM users WHERE id = $1")
            .bind(ana)
            .fetch_one(&pool)
            .await
            .expect("read");
    assert_eq!(
        kept,
        (
            foxden_auth::DEFAULT_AUTHENTICATION_PROVIDER.to_owned(),
            Some("hash".to_owned())
        )
    );

    // The same person cannot also be ben's.
    let taken = approved_for(
        &database,
        &client,
        &served,
        provider,
        OidcPurpose::Link(ben),
    )
    .await
    .expect("approved");
    let finished = foxden_auth::finish_oidc_sign_in(
        &database,
        &client,
        taken.callback(),
        Some(ben),
        context(),
    )
    .await;
    assert!(
        matches!(finished, Err(OidcSignInError::AlreadyLinked)),
        "{finished:?}"
    );

    // Unlinked by herself; a provider keeping a password is not.
    let providers = database.sign_in_providers();
    assert_eq!(
        providers.unlink_own(provider, ana).await.expect("unlink"),
        OwnUnlinking::Unlinked
    );
    assert_eq!(
        providers.unlink_own(provider, ana).await.expect("unlink"),
        OwnUnlinking::NotLinked
    );
    sqlx::query("UPDATE users SET authentication_provider_id = $2 WHERE id = $1")
        .bind(ben)
        .bind(foxden_auth::authentication_provider_id(provider))
        .execute(&pool)
        .await
        .expect("provider");
    assert!(providers.link(provider, "s-ben", ben).await.expect("link"));
    assert_eq!(
        providers.unlink_own(provider, ben).await.expect("unlink"),
        OwnUnlinking::KeepsPassword
    );
}

#[foxden_test_database::test]
async fn an_administrator_tests_a_provider(pool: PgPool) {
    let database = Database::from_pool(pool.clone()).await.expect("database");
    let client = OidcClient::new().expect("client");
    let served = identity_provider(Signing::Rs256, Tamper::Nothing, &[]).await;
    let provider = add_provider(&database, &served, json!({})).await;
    let stored = database
        .sign_in_providers()
        .get(provider)
        .await
        .expect("read")
        .expect("provider");
    let check = foxden_auth::check_oidc_provider(&client, &stored)
        .await
        .expect("checked");
    assert_eq!(check.issuer, served.issuer);
    assert_eq!(check.key_count, 2);
    assert!(check.has_userinfo);
    let mut moved = stored.clone();
    moved.settings["Issuer"] = json!("http://127.0.0.1:9/nowhere");
    let failed = foxden_auth::check_oidc_provider(&client, &moved).await;
    assert!(
        matches!(failed, Err(OidcError::Unavailable(_))),
        "{failed:?}"
    );
}
