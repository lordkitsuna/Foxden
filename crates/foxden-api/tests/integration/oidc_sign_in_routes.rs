//! P19.3g: signing in through an OpenID Connect provider over
//! `/foxden/SignIn` (ADR 0063), against the in-process provider of
//! `foxden-test-oidc`.

use axum::body;
use axum::body::Body;
use axum::http::Method;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use foxden_api::ClientOrigin;
use foxden_test_oidc::IdentityProvider;
use foxden_test_oidc::Served;
use foxden_test_oidc::Signing;
use foxden_test_oidc::Tamper;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;
use tower::ServiceExt;
use url::Url;

use crate::common;
use common::Fixture;

/// The provider's configured redirect address: another host than the
/// requests' (`media.example`), which never choose it.
const REDIRECT_URI: &str = "https://jf.home.example/web/login/oidc/callback";
/// A browser's client fields, as the web client sends them.
const BROWSER: &str =
    r#"MediaBrowser Client="Foxden Web", Device="Web Browser", DeviceId="browser-1", Version="1""#;

/// An anonymous request from `https://media.example` with JSON `body`.
async fn anonymous(
    f: &Fixture,
    method: Method,
    uri: &str,
    body: Option<&Value>,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::AUTHORIZATION, BROWSER);
    if body.is_some() {
        request = request.header(header::CONTENT_TYPE, "application/json");
    }
    let body = body.map_or_else(Body::empty, |body| Body::from(body.to_string()));
    let mut request = request.body(body).expect("request");
    let origin = ClientOrigin {
        scheme: "https".to_owned(),
        host: Some("media.example".to_owned()),
        ..ClientOrigin::unknown()
    };
    request.extensions_mut().insert(origin);
    let response = f.app.clone().oneshot(request).await.expect("infallible");
    let status = response.status();
    let bytes = body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn identity_provider() -> Served {
    IdentityProvider {
        client_id: "jellyfin".to_owned(),
        client_secret: "client-secret".to_owned(),
        signing: Signing::Rs256,
        tamper: Tamper::Nothing,
        userinfo_only: Vec::new(),
    }
    .serve()
    .await
}

async fn add_provider(f: &Fixture, kind: &str, enabled: bool, settings: Value) -> String {
    let body = json!({
        "Kind": kind,
        "Name": format!("{kind} {enabled}"),
        "Enabled": enabled,
        "Settings": settings,
        "Secret": "client-secret",
    });
    let (status, text) = common::post(f, "admin-token", "/foxden/AuthProviders", &body).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let provider: Value = serde_json::from_str(&text).expect("JSON");
    provider["Id"].as_str().expect("id").to_owned()
}

fn oidc_settings(served: &Served) -> Value {
    json!({"Issuer": served.issuer, "ClientId": "jellyfin", "RedirectUri": REDIRECT_URI, "CreateUsers": true})
}

/// Begins a sign-in and approves it at the provider: the callback's
/// query, and the binding.
async fn approved(f: &Fixture, served: &Served, provider: &str) -> (Url, String) {
    let start = json!({"ReturnTo": "/web/home"});
    let uri = format!("/foxden/SignIn/Oidc/{provider}/Start");
    let (status, started) = anonymous(f, Method::POST, &uri, Some(&start)).await;
    assert_eq!(status, StatusCode::OK, "{started}");
    let url = started["Url"].as_str().expect("url");
    let back = Url::parse(&served.approve(url).expect("approved")).expect("callback");
    assert!(
        back.as_str().starts_with(&format!("{REDIRECT_URI}?")),
        "{back}"
    );
    (
        back,
        started["Binding"].as_str().expect("binding").to_owned(),
    )
}

fn finish_body(back: &Url, binding: &str) -> Value {
    let answer = |name: &str| {
        back.query_pairs()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
    };
    json!({"State": answer("state"), "Code": answer("code"), "Iss": answer("iss"), "Binding": binding})
}

#[foxden_test_database::test]
async fn buttons_name_the_enabled_oidc_providers(pool: PgPool) {
    let f = common::fixture(pool).await;
    let served = identity_provider().await;
    let enabled = add_provider(&f, "Oidc", true, oidc_settings(&served)).await;
    add_provider(&f, "Oidc", false, oidc_settings(&served)).await;
    let ldap = json!({"Url": "ldap://127.0.0.1:1", "AllowPlaintext": true, "BaseDn": "dc=example"});
    add_provider(&f, "Ldap", true, ldap).await;
    let (status, buttons) = anonymous(&f, Method::GET, "/foxden/SignIn/Providers", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(buttons, json!([{"Id": enabled, "Name": "Oidc true"}]));
}

#[foxden_test_database::test]
async fn a_person_signs_in_and_gets_a_session(pool: PgPool) {
    let f = common::fixture(pool).await;
    let served = identity_provider().await;
    let provider = add_provider(&f, "Oidc", true, oidc_settings(&served)).await;
    served.sign_in_as("s-gina", &json!({"preferred_username": "gina"}));
    let (back, binding) = approved(&f, &served, &provider).await;
    let body = finish_body(&back, &binding);
    let (status, session) =
        anonymous(&f, Method::POST, "/foxden/SignIn/Oidc/Finish", Some(&body)).await;
    assert_eq!(status, StatusCode::OK, "{session}");
    assert_eq!(session["ReturnTo"], "/web/home");
    assert_eq!(session["User"]["Name"], "gina");
    assert_eq!(session["SessionInfo"]["DeviceId"], "browser-1");
    let token = session["AccessToken"].as_str().expect("token");
    let (status, me) = common::get(&f, token, "/Users/Me").await;
    assert_eq!(status, StatusCode::OK, "{me}");

    // Used once.
    let (status, _) = anonymous(&f, Method::POST, "/foxden/SignIn/Oidc/Finish", Some(&body)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[foxden_test_database::test]
async fn another_browser_or_a_bad_start_is_refused(pool: PgPool) {
    let f = common::fixture(pool).await;
    let served = identity_provider().await;
    let provider = add_provider(&f, "Oidc", true, oidc_settings(&served)).await;
    served.sign_in_as("s-gina", &json!({"preferred_username": "gina"}));
    let (back, _) = approved(&f, &served, &provider).await;
    let body = finish_body(&back, "someone-elses");
    let (status, _) = anonymous(&f, Method::POST, "/foxden/SignIn/Oidc/Finish", Some(&body)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let users: i64 = sqlx::query_scalar("SELECT count(*) FROM users WHERE username = 'gina'")
        .fetch_one(f.state.database.pool())
        .await
        .expect("count");
    assert_eq!(users, 0);

    let uri = format!("/foxden/SignIn/Oidc/{provider}/Start");
    let long = json!({"ReturnTo": "/".repeat(4096)});
    let (status, _) = anonymous(&f, Method::POST, &uri, Some(&long)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let unknown = format!(
        "/foxden/SignIn/Oidc/{}/Start",
        uuid::Uuid::new_v4().simple()
    );
    let start = json!({});
    let (status, _) = anonymous(&f, Method::POST, &unknown, Some(&start)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// A provider switched off is not found, as its docs say (audit, 2026-12-27:
/// they said 409).
#[foxden_test_database::test]
async fn a_switched_off_provider_is_not_found(pool: PgPool) {
    let f = common::fixture(pool).await;
    let served = identity_provider().await;
    let provider = add_provider(&f, "Oidc", false, oidc_settings(&served)).await;
    let start = json!({"ReturnTo": "/web/home"});
    let uri = format!("/foxden/SignIn/Oidc/{provider}/Start");
    let (status, _) = anonymous(&f, Method::POST, &uri, Some(&start)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let link = format!("/foxden/SignIn/Oidc/{provider}/Link");
    let start = json!({"ReturnTo": "/web/settings/sign-in", "Password": ""});
    let (status, _) = common::post(&f, "erin-token", &link, &start).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[foxden_test_database::test]
async fn a_user_links_and_unlinks_their_own_account(pool: PgPool) {
    let f = common::fixture(pool).await;
    let served = identity_provider().await;
    let provider = add_provider(&f, "Oidc", true, oidc_settings(&served)).await;
    served.sign_in_as("s-erin", &json!({"preferred_username": "not-erin"}));
    let link = format!("/foxden/SignIn/Oidc/{provider}/Link");
    // Erin has no password: an empty one is hers.
    let start = json!({"ReturnTo": "/web/settings/sign-in", "Password": ""});

    let (status, _) = anonymous(&f, Method::POST, &link, Some(&start)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "signed in only");
    let wrong = json!({"ReturnTo": "/web/settings/sign-in", "Password": "guess"});
    let (status, _) = common::post(&f, "erin-token", &link, &wrong).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "the current password is needed"
    );
    let begin = || async {
        let (status, started) = common::post(&f, "erin-token", &link, &start).await;
        assert_eq!(status, StatusCode::OK, "{started}");
        let started: Value = serde_json::from_str(&started).expect("JSON");
        let url = started["Url"].as_str().expect("url");
        assert!(url.contains("prompt=login"), "a fresh sign-in: {url}");
        let back = Url::parse(&served.approve(url).expect("approved")).expect("callback");
        finish_body(&back, started["Binding"].as_str().expect("binding"))
    };

    // Finished in another user's request (or none): refused.
    let carried = begin().await;
    let (status, _) = common::post(&f, "admin-token", "/foxden/SignIn/Oidc/Finish", &carried).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let carried = begin().await;
    let (status, _) = anonymous(
        &f,
        Method::POST,
        "/foxden/SignIn/Oidc/Finish",
        Some(&carried),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let own = begin().await;
    let (status, linked) = common::post(&f, "erin-token", "/foxden/SignIn/Oidc/Finish", &own).await;
    assert_eq!(status, StatusCode::OK, "{linked}");
    let linked: Value = serde_json::from_str(&linked).expect("JSON");
    assert_eq!(
        linked,
        json!({"Linked": true, "ReturnTo": "/web/settings/sign-in"})
    );
    let (status, identities) = common::get(&f, "erin-token", "/foxden/SignIn/Identities").await;
    assert_eq!(status, StatusCode::OK);
    let identities: Value = serde_json::from_str(&identities).expect("JSON");
    assert_eq!(identities[0]["ProviderId"], provider.as_str());
    assert_eq!(identities[0]["Subject"], "s-erin");
    assert_eq!(identities[0]["KeepsPassword"], false);
    assert_eq!(identities.as_array().map(Vec::len), Some(1));

    // The link signs her in as erin, not as a new "not-erin".
    let (back, binding) = approved(&f, &served, &provider).await;
    let body = finish_body(&back, &binding);
    let (status, session) =
        anonymous(&f, Method::POST, "/foxden/SignIn/Oidc/Finish", Some(&body)).await;
    assert_eq!(status, StatusCode::OK, "{session}");
    assert_eq!(session["User"]["Name"], "erin");

    let (status, _) = common::send(&f, Method::DELETE, "erin-token", &link, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = common::send(&f, Method::DELETE, "erin-token", &link, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// A user who signs in through an OpenID Connect provider has no password
/// to confirm a link with: refused before any password check, so the
/// attempts never count towards the lockout.
#[foxden_test_database::test]
async fn a_user_without_a_password_is_refused_without_a_lockout(pool: PgPool) {
    let f = common::fixture(pool).await;
    let served = identity_provider().await;
    let keeper = add_provider(&f, "Oidc", true, oidc_settings(&served)).await;
    let other = add_provider(&f, "Oidc", false, oidc_settings(&served)).await;
    let erin = f.users[1].simple().to_string();
    let (status, text) = common::get(&f, "admin-token", &format!("/Users/{erin}")).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let user: Value = serde_json::from_str(&text).expect("JSON");
    let mut policy = user["Policy"].clone();
    policy["AuthenticationProviderId"] = Value::from(keeper.as_str());
    let uri = format!("/Users/{erin}/Policy");
    let (status, text) = common::post(&f, "admin-token", &uri, &policy).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{text}");

    let link = format!("/foxden/SignIn/Oidc/{other}/Link");
    let guess = json!({"ReturnTo": "/web/settings/sign-in", "Password": "guess"});
    for _ in 0..4 {
        let (status, text) = common::post(&f, "erin-token", &link, &guess).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{text}");
        assert!(text.contains("no password"), "a clear answer: {text}");
    }
    let (status, text) = common::get(&f, "admin-token", &format!("/Users/{erin}")).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let user: Value = serde_json::from_str(&text).expect("JSON");
    assert_eq!(user["Policy"]["IsDisabled"], false, "not locked out");
    assert_eq!(
        user["Policy"]["InvalidLoginAttemptCount"], 0,
        "no failed sign-in counted"
    );
}

#[foxden_test_database::test]
async fn an_administrator_tests_an_oidc_provider(pool: PgPool) {
    let f = common::fixture(pool).await;
    let served = identity_provider().await;
    let provider = add_provider(&f, "Oidc", false, oidc_settings(&served)).await;
    let uri = format!("/foxden/AuthProviders/{provider}/Test");
    let (status, tested) = common::post(&f, "admin-token", &uri, &json!({})).await;
    assert_eq!(status, StatusCode::OK, "{tested}");
    let tested: Value = serde_json::from_str(&tested).expect("JSON");
    assert_eq!(tested["Success"], true, "{tested}");
    assert_eq!(tested["Provider"]["Issuer"], served.issuer.as_str());
    assert_eq!(tested["Provider"]["KeyCount"], 2);
}
