//! P19.3a: `/foxden/AuthProviders`, `/Auth/Providers`, and users whose
//! provider is not available being refused (ADR 0063).

use axum::body;
use axum::body::Body;
use axum::http::Method;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;
use tower::ServiceExt;

use crate::common;
use common::Fixture;

fn ldap() -> Value {
    json!({
        "Kind": "ldap",
        "Name": "Office directory",
        "Settings": {"Url": "ldaps://dir.example", "BaseDn": "ou=people,dc=example"},
        "Secret": "bind-password",
    })
}

async fn create(f: &Fixture, body: &Value) -> Value {
    let (status, text) = common::post(f, "admin-token", "/foxden/AuthProviders", body).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert!(
        !text.contains("bind-password"),
        "the secret is never answered: {text}"
    );
    serde_json::from_str(&text).expect("JSON")
}

async fn log_in(f: &Fixture, name: &str, password: &str) -> StatusCode {
    let request = Request::post("/Users/AuthenticateByName")
        .header(
            header::AUTHORIZATION,
            "MediaBrowser Client=\"Phone\", Device=\"Pixel\", DeviceId=\"pixel-1\", Version=\"3\"",
        )
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({"Username": name, "Pw": password}).to_string(),
        ))
        .expect("request");
    let response = f.app.clone().oneshot(request).await.expect("infallible");
    let status = response.status();
    let _ = body::to_bytes(response.into_body(), usize::MAX).await;
    status
}

async fn set_provider(f: &Fixture, provider: &str) {
    sqlx::query("UPDATE users SET authentication_provider_id = $2 WHERE id = $1")
        .bind(f.users[1])
        .bind(provider)
        .execute(f.state.database.pool())
        .await
        .expect("updated");
}

#[foxden_test_database::test]
async fn providers_are_kept_checked_and_listed(pool: PgPool) {
    let f = common::fixture(pool).await;
    let provider = create(&f, &ldap()).await;
    assert_eq!(provider["Kind"], "Ldap");
    assert_eq!(provider["Enabled"], false, "off when made");
    assert_eq!(provider["HasSecret"], true);
    assert_eq!(
        provider["Settings"]["UserFilter"], "(uid={username})",
        "defaults filled in"
    );
    let id = provider["Id"].as_str().expect("id").to_owned();
    let path = format!("/foxden/AuthProviders/{id}");

    let (status, listed) = common::get(&f, "admin-token", "/Auth/Providers").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        !listed.contains(&id),
        "a disabled provider is not offered: {listed}"
    );
    let (status, text) = common::post(&f, "admin-token", &path, &json!({"Enabled": true})).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let updated: Value = serde_json::from_str(&text).expect("JSON");
    assert_eq!(updated["HasSecret"], true, "an absent secret is kept");
    assert_eq!(updated["Name"], "Office directory");
    let (_, listed) = common::get(&f, "admin-token", "/Auth/Providers").await;
    let listed: Vec<Value> = serde_json::from_str(&listed).expect("JSON");
    assert_eq!(listed.len(), 2, "{listed:?}");
    assert_eq!(listed[1]["Id"], id.as_str(), "named by its GUID");
    assert_eq!(listed[1]["Name"], "Office directory");

    let (_, text) = common::post(&f, "admin-token", &path, &json!({"Secret": ""})).await;
    assert!(
        text.contains(r#""HasSecret":false"#),
        "an empty secret removes it: {text}"
    );
    let (status, text) = common::get(&f, "admin-token", &path).await;
    assert_eq!(status, StatusCode::OK);
    assert!(text.contains(r#""Enabled":true"#), "{text}");

    let refusals = [
        json!({"Kind": "Saml", "Name": "x"}),
        json!({"Kind": "Ldap", "Name": "x"}),
        json!({"Kind": "Ldap", "Name": "", "Settings": ldap()["Settings"]}),
        json!({"Kind": "Oidc", "Name": "x", "Settings": {"Issuer": "http://id.example", "ClientId": "c"}}),
    ];
    for body in refusals {
        let (status, text) = common::post(&f, "admin-token", "/foxden/AuthProviders", &body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {text}");
    }
    let (status, _) = common::post(&f, "admin-token", &path, &json!({"Kind": "Oidc"})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "the kind is fixed");
    let (status, text) = common::send(&f, Method::DELETE, "admin-token", &path, None).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(text, r#"{"GivenPasswords":[]}"#, "no users of its own");
    let (status, _) = common::get(&f, "admin-token", &path).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// A provider's user without a local password is never left with an
/// empty one: a policy save naming the local password keeps their
/// provider, and turning the provider off gives them a generated
/// password, answered once; removing it later gives none again.
#[foxden_test_database::test]
async fn a_providers_users_get_passwords_when_it_goes(pool: PgPool) {
    let f = common::fixture(pool).await;
    let erin = f.users[1];
    let provider = create(&f, &ldap()).await;
    let id = provider["Id"].as_str().expect("id").to_owned();
    let path = format!("/foxden/AuthProviders/{id}");
    let (status, _) = common::post(&f, "admin-token", &path, &json!({"Enabled": true})).await;
    assert_eq!(status, StatusCode::OK);
    set_provider(&f, &id).await;

    // Stock jellyfin-web posts the default provider for one it does not list.
    let (_, user) = common::get(&f, "admin-token", &format!("/Users/{erin}")).await;
    let mut policy = serde_json::from_str::<Value>(&user).expect("JSON")["Policy"].clone();
    policy["AuthenticationProviderId"] = json!(foxden_auth::DEFAULT_AUTHENTICATION_PROVIDER);
    let (status, text) =
        common::post(&f, "admin-token", &format!("/Users/{erin}/Policy"), &policy).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{text}");
    assert_eq!(
        log_in(&f, "erin", "").await,
        StatusCode::UNAUTHORIZED,
        "still the provider's"
    );

    let (status, text) = common::post(&f, "admin-token", &path, &json!({"Enabled": false})).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let answer: Value = serde_json::from_str(&text).expect("JSON");
    let given = answer["GivenPasswords"]
        .as_array()
        .expect("passwords given");
    assert_eq!(given.len(), 1, "{text}");
    assert_eq!(given[0]["UserName"], "erin");
    let password = given[0]["Password"].as_str().expect("a password");
    assert_eq!(password.len(), 23, "four groups of five: {password}");
    assert_eq!(log_in(&f, "erin", "").await, StatusCode::UNAUTHORIZED);
    assert_eq!(log_in(&f, "erin", password).await, StatusCode::OK);
    let (_, text) = common::get(&f, "admin-token", &path).await;
    assert!(!text.contains("GivenPasswords"), "shown once: {text}");

    set_provider(&f, &id).await;
    let (status, text) = common::send(&f, Method::DELETE, "admin-token", &path, None).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(text, r#"{"GivenPasswords":[]}"#, "erin has a password now");
    assert_eq!(
        log_in(&f, "erin", password).await,
        StatusCode::OK,
        "the local one"
    );
}

#[foxden_test_database::test]
async fn providers_are_offered_by_name_and_odd_bodies_refused(pool: PgPool) {
    let f = common::fixture(pool).await;
    for name in ["Zeta", "Alpha"] {
        let mut body = ldap();
        body["Name"] = json!(name);
        body["Enabled"] = json!(true);
        create(&f, &body).await;
    }
    let (_, listed) = common::get(&f, "admin-token", "/Auth/Providers").await;
    let listed: Vec<Value> = serde_json::from_str(&listed).expect("JSON");
    let names: Vec<&str> = listed
        .iter()
        .filter_map(|pair| pair["Name"].as_str())
        .collect();
    assert_eq!(
        names,
        ["Default", "Alpha", "Zeta"],
        "Default first, then by name"
    );

    let provider = create(&f, &ldap()).await;
    let path = format!(
        "/foxden/AuthProviders/{}",
        provider["Id"].as_str().expect("id")
    );
    let mut long_secret = ldap();
    long_secret["Secret"] = json!("x".repeat(4097));
    let mut as_array = ldap();
    as_array["Settings"] = json!(["ldaps://x", false, false, "", "dc=x"]);
    for body in [long_secret, as_array] {
        let (status, text) = common::post(&f, "admin-token", "/foxden/AuthProviders", &body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{text}");
    }
    let (status, _) = common::post(&f, "admin-token", &path, &json!({"Kind": "Saml"})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "an unknown kind");
    let (status, text) = common::post(
        &f,
        "admin-token",
        &path,
        &json!({"Kind": "LDAP", "Settings": null}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the same kind, settings kept: {text}"
    );
}

#[foxden_test_database::test]
async fn providers_are_for_administrators(pool: PgPool) {
    let f = common::fixture(pool).await;
    let provider = create(&f, &ldap()).await;
    let path = format!(
        "/foxden/AuthProviders/{}",
        provider["Id"].as_str().expect("id")
    );
    let (status, _) = common::get(&f, "erin-token", "/foxden/AuthProviders").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = common::post(&f, "erin-token", "/foxden/AuthProviders", &ldap()).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = common::get(&f, "erin-token", &path).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = common::post(&f, "erin-token", &path, &json!({"Enabled": true})).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = common::send(&f, Method::DELETE, "erin-token", &path, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = common::get(&f, "admin-token", "/foxden/AuthProviders/not-an-id").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let unknown = "/foxden/AuthProviders/00000000000000000000000000000001";
    let (status, _) = common::post(&f, "admin-token", unknown, &json!({"Enabled": true})).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[foxden_test_database::test]
async fn a_user_whose_provider_is_not_available_is_refused(pool: PgPool) {
    let f = common::fixture(pool).await;
    set_provider(&f, foxden_auth::DEFAULT_AUTHENTICATION_PROVIDER).await;
    assert_eq!(
        log_in(&f, "erin", "").await,
        StatusCode::OK,
        "the local password"
    );
    // As imported from a Jellyfin that used the LDAP plugin.
    set_provider(
        &f,
        "Jellyfin.Plugin.LDAP_Auth.LdapAuthenticationProviderPlugin",
    )
    .await;
    assert_eq!(
        log_in(&f, "erin", "").await,
        StatusCode::UNAUTHORIZED,
        "never the local password"
    );
    let provider = create(&f, &ldap()).await;
    let id = provider["Id"].as_str().expect("id");
    set_provider(&f, id).await;
    assert_eq!(
        log_in(&f, "erin", "").await,
        StatusCode::UNAUTHORIZED,
        "disabled"
    );
    set_provider(&f, "").await;
    assert_eq!(
        log_in(&f, "erin", "").await,
        StatusCode::OK,
        "none named is the default"
    );
}

/// Posts `body` to the provider at `path`: the status, and whether the
/// provider has a secret then.
async fn save(f: &Fixture, path: &str, body: &Value) -> (StatusCode, bool) {
    let (status, text) = common::post(f, "admin-token", path, body).await;
    assert!(!text.contains("bind-password"), "never answered: {text}");
    let (_, stored) = common::get(f, "admin-token", path).await;
    let stored: Value = serde_json::from_str(&stored).expect("JSON");
    (status, stored["HasSecret"] == true)
}

/// Audit (2026-12-25): a stored secret is not kept when the settings
/// would send it to another server; the save must give it again.
#[foxden_test_database::test]
async fn an_ldap_secret_is_not_kept_for_another_server(pool: PgPool) {
    let f = common::fixture(pool).await;
    let provider = create(&f, &ldap()).await;
    let path = format!(
        "/foxden/AuthProviders/{}",
        provider["Id"].as_str().expect("id")
    );
    let settings = |url: &str, start_tls: bool| {
        json!({"Settings": {
            "Url": url,
            "StartTls": start_tls,
            "BaseDn": "ou=people,dc=elsewhere",
        }})
    };
    assert_eq!(
        save(&f, &path, &settings("ldaps://DIR.example/", false)).await,
        (StatusCode::OK, true),
        "the same server: kept"
    );
    for moved in [
        settings("ldaps://attacker.example", false),
        settings("ldaps://dir.example:1636", false),
        settings("ldap://dir.example", true),
    ] {
        let (status, text) = common::post(&f, "admin-token", &path, &moved).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{moved}: {text}");
        assert!(text.contains("enter the secret again"), "{text}");
    }
    let (_, stored) = common::get(&f, "admin-token", &path).await;
    assert!(
        stored.contains("ldaps://DIR.example/"),
        "nothing saved: {stored}"
    );
    let mut given = settings("ldaps://other.example", false);
    given["Secret"] = json!("new-password");
    assert_eq!(
        save(&f, &path, &given).await,
        (StatusCode::OK, true),
        "with the secret given again"
    );
    let mut removed = settings("ldaps://third.example", false);
    removed["Secret"] = json!("");
    assert_eq!(
        save(&f, &path, &removed).await,
        (StatusCode::OK, false),
        "or removed"
    );
    assert_eq!(
        save(&f, &path, &settings("ldaps://fourth.example", false)).await,
        (StatusCode::OK, false),
        "no secret to send anywhere"
    );
}

#[foxden_test_database::test]
async fn an_oidc_secret_is_not_kept_for_another_issuer(pool: PgPool) {
    let f = common::fixture(pool).await;
    let settings = |issuer: &str| {
        json!({
            "Issuer": issuer,
            "ClientId": "jf",
            "RedirectUri": "https://media.example/web/login/oidc/callback",
        })
    };
    let provider = create(
        &f,
        &json!({
            "Kind": "Oidc",
            "Name": "Sso",
            "Settings": settings("https://sso.example"),
            "Secret": "bind-password",
        }),
    )
    .await;
    let path = format!(
        "/foxden/AuthProviders/{}",
        provider["Id"].as_str().expect("id")
    );
    let mut renamed = settings("https://sso.example/");
    renamed["ClientId"] = json!("another-client");
    assert_eq!(
        save(&f, &path, &json!({"Settings": renamed})).await,
        (StatusCode::OK, true),
        "the same issuer (a trailing / aside): kept"
    );
    let moved = json!({"Settings": settings("https://attacker.example")});
    let (status, text) = common::post(&f, "admin-token", &path, &moved).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{text}");
    assert!(text.contains("Issuer changed"), "{text}");
    let mut given = moved;
    given["Secret"] = json!("another-secret");
    assert_eq!(
        save(&f, &path, &given).await,
        (StatusCode::OK, true),
        "with the secret given again"
    );
}
