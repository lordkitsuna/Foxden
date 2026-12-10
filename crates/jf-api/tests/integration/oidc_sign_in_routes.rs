//! P19.3g: signing in through an OpenID Connect provider over
//! `/rs/SignIn` (ADR 0063), against the in-process provider of
//! `jf-test-oidc`.

use axum::body;
use axum::body::Body;
use axum::http::Method;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use jf_api::ClientOrigin;
use jf_test_oidc::IdentityProvider;
use jf_test_oidc::Served;
use jf_test_oidc::Signing;
use jf_test_oidc::Tamper;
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
const BROWSER: &str = r#"MediaBrowser Client="Jellyfin RS Web", Device="Web Browser", DeviceId="browser-1", Version="1""#;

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
    let (status, text) = common::post(f, "admin-token", "/rs/AuthProviders", &body).await;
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
    let uri = format!("/rs/SignIn/Oidc/{provider}/Start");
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

#[jf_test_database::test]
async fn buttons_name_the_enabled_oidc_providers(pool: PgPool) {
    let f = common::fixture(pool).await;
    let served = identity_provider().await;
    let enabled = add_provider(&f, "Oidc", true, oidc_settings(&served)).await;
    add_provider(&f, "Oidc", false, oidc_settings(&served)).await;
    let ldap = json!({"Url": "ldap://127.0.0.1:1", "AllowPlaintext": true, "BaseDn": "dc=example"});
    add_provider(&f, "Ldap", true, ldap).await;
    let (status, buttons) = anonymous(&f, Method::GET, "/rs/SignIn/Providers", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(buttons, json!([{"Id": enabled, "Name": "Oidc true"}]));
}

#[jf_test_database::test]
async fn a_person_signs_in_and_gets_a_session(pool: PgPool) {
    let f = common::fixture(pool).await;
    let served = identity_provider().await;
    let provider = add_provider(&f, "Oidc", true, oidc_settings(&served)).await;
    served.sign_in_as("s-gina", &json!({"preferred_username": "gina"}));
    let (back, binding) = approved(&f, &served, &provider).await;
    let body = finish_body(&back, &binding);
    let (status, session) =
        anonymous(&f, Method::POST, "/rs/SignIn/Oidc/Finish", Some(&body)).await;
    assert_eq!(status, StatusCode::OK, "{session}");
    assert_eq!(session["ReturnTo"], "/web/home");
    assert_eq!(session["User"]["Name"], "gina");
    assert_eq!(session["SessionInfo"]["DeviceId"], "browser-1");
    let token = session["AccessToken"].as_str().expect("token");
    let (status, me) = common::get(&f, token, "/Users/Me").await;
    assert_eq!(status, StatusCode::OK, "{me}");

    // Used once.
    let (status, _) = anonymous(&f, Method::POST, "/rs/SignIn/Oidc/Finish", Some(&body)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[jf_test_database::test]
async fn another_browser_or_a_bad_start_is_refused(pool: PgPool) {
    let f = common::fixture(pool).await;
    let served = identity_provider().await;
    let provider = add_provider(&f, "Oidc", true, oidc_settings(&served)).await;
    served.sign_in_as("s-gina", &json!({"preferred_username": "gina"}));
    let (back, _) = approved(&f, &served, &provider).await;
    let body = finish_body(&back, "someone-elses");
    let (status, _) = anonymous(&f, Method::POST, "/rs/SignIn/Oidc/Finish", Some(&body)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let users: i64 = sqlx::query_scalar("SELECT count(*) FROM users WHERE username = 'gina'")
        .fetch_one(f.state.database.pool())
        .await
        .expect("count");
    assert_eq!(users, 0);

    let uri = format!("/rs/SignIn/Oidc/{provider}/Start");
    let long = json!({"ReturnTo": "/".repeat(4096)});
    let (status, _) = anonymous(&f, Method::POST, &uri, Some(&long)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let unknown = format!("/rs/SignIn/Oidc/{}/Start", uuid::Uuid::new_v4().simple());
    let start = json!({});
    let (status, _) = anonymous(&f, Method::POST, &unknown, Some(&start)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
