//! P19.3d: an administrator links and unlinks a user's identity at a
//! sign-in provider; a linked user's password is the provider's (ADR 0063).

use axum::body;
use axum::body::Body;
use axum::http::Method;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use foxden_test_ldap::Directory;
use foxden_test_ldap::Entry;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;
use tower::ServiceExt;

use crate::common;
use common::Fixture;

async fn provider(f: &Fixture, url: &str) -> String {
    let body = json!({
        "Kind": "Ldap",
        "Name": "Office",
        "Enabled": true,
        "Settings": {"Url": url, "AllowPlaintext": true, "BaseDn": "dc=example"},
    });
    let (status, text) = common::post(f, "admin-token", "/foxden/AuthProviders", &body).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let provider: Value = serde_json::from_str(&text).expect("JSON");
    provider["Id"].as_str().expect("id").to_owned()
}

async fn provider_of(f: &Fixture, user: uuid::Uuid) -> String {
    sqlx::query_scalar("SELECT authentication_provider_id FROM users WHERE id = $1")
        .bind(user)
        .fetch_one(f.state.database.pool())
        .await
        .expect("read")
}

#[foxden_test_database::test]
async fn an_administrator_links_and_unlinks(pool: PgPool) {
    let f = common::fixture(pool).await;
    let served = Directory {
        entries: vec![Entry::new(
            "uid=gina,dc=example",
            "gina-pw",
            &[("uid", "gina"), ("entryUUID", "s-gina")],
        )],
        anonymous_search: true,
        ..Directory::default()
    }
    .serve()
    .await;
    let id = provider(&f, &served.url).await;
    let erin = f.users[1];
    let path = format!("/foxden/Users/{}/Identities", erin.simple());

    let (status, _) = common::get(&f, "erin-token", &path).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "administrators only");
    for body in [
        json!({"ProviderId": id}),
        json!({"ProviderId": id, "Username": "gina", "Subject": "s"}),
        json!({"ProviderId": id, "Username": "nobody"}),
        json!({"ProviderId": uuid::Uuid::nil(), "Subject": "s"}),
    ] {
        let (status, text) = common::post(&f, "admin-token", &path, &body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {text}");
    }
    let link = json!({"ProviderId": id, "Username": "gina"});
    let (status, text) = common::post(&f, "admin-token", &path, &link).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let linked: Value = serde_json::from_str(&text).expect("JSON");
    assert_eq!(linked["Subject"], "s-gina", "looked up in the directory");
    assert_eq!(linked["ProviderName"], "Office");
    assert_eq!(
        provider_of(&f, erin).await,
        id.replace('-', ""),
        "signs in through it"
    );
    let (status, _) = common::post(&f, "admin-token", &path, &link).await;
    assert_eq!(status, StatusCode::OK, "the same link again is a link");
    let other = json!({"ProviderId": id, "Subject": "s-other"});
    let (status, _) = common::post(&f, "admin-token", &path, &other).await;
    assert_eq!(status, StatusCode::CONFLICT, "linked there already");
    let admin_path = format!("/foxden/Users/{}/Identities", f.users[0].simple());
    let by_subject = json!({"ProviderId": id, "Subject": "s-gina"});
    let (status, _) = common::post(&f, "admin-token", &admin_path, &by_subject).await;
    assert_eq!(status, StatusCode::CONFLICT, "the identity is erin's");
    let (status, text) = common::get(&f, "admin-token", &path).await;
    assert_eq!(status, StatusCode::OK);
    let listed: Value = serde_json::from_str(&text).expect("JSON");
    assert_eq!(listed.as_array().map(Vec::len), Some(1), "{text}");

    // The provider keeps erin's password now.
    let user = format!("/Users/{}", erin.simple());
    let (_, text) = common::get(&f, "admin-token", &user).await;
    let dto: Value = serde_json::from_str(&text).expect("JSON");
    assert_eq!(dto["HasPassword"], true);
    let password = format!("/Users/Password?userId={}", erin.simple());
    for body in [json!({"NewPw": "local"}), json!({"ResetPassword": true})] {
        let (status, _) = common::post(&f, "admin-token", &password, &body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    }

    let hash: Option<String> = sqlx::query_scalar("SELECT password_hash FROM users WHERE id = $1")
        .bind(erin)
        .fetch_one(f.state.database.pool())
        .await
        .expect("read");
    assert_eq!(hash, None, "no local password while linked");

    let unlink = format!("{path}/{id}");
    let new_pw = json!({"NewPw": "fresh"});
    let (status, _) = common::send(&f, Method::DELETE, "erin-token", &unlink, Some(&new_pw)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "administrators only");
    let (status, _) =
        common::send(&f, Method::DELETE, "admin-token", &unlink, Some(&json!({}))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "never without a password");
    let (status, _) = common::send(&f, Method::DELETE, "admin-token", &unlink, Some(&new_pw)).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = common::send(&f, Method::DELETE, "admin-token", &unlink, Some(&new_pw)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        log_in(&f, "erin", "").await,
        StatusCode::UNAUTHORIZED,
        "no empty password"
    );
    assert_eq!(log_in(&f, "erin", "fresh").await, StatusCode::OK);
    assert_eq!(
        provider_of(&f, erin).await,
        foxden_auth::DEFAULT_AUTHENTICATION_PROVIDER,
        "the local password again"
    );
    let (status, _) = common::post(&f, "admin-token", &password, &json!({"NewPw": "local"})).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
}

#[foxden_test_database::test]
async fn a_provider_named_any_way_is_unlinked_and_checked(pool: PgPool) {
    let f = common::fixture(pool).await;
    let id = provider(&f, "ldap://127.0.0.1:1").await;
    let erin = f.users[1];
    let path = format!("/foxden/Users/{}/Identities", erin.simple());
    let (status, _) = common::post(
        &f,
        "erin-token",
        &path,
        &json!({"ProviderId": id, "Subject": "s"}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "administrators only");
    let (status, _) = common::post(
        &f,
        "admin-token",
        &path,
        &json!({"ProviderId": id, "Username": "gina"}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "the directory is down");
    let oidc = json!({
        "Kind": "Oidc",
        "Name": "Sso",
        "Settings": {"Issuer": "https://sso.example", "ClientId": "jf", "RedirectUri": "https://media.example/web/login/oidc/callback"},
    });
    let (status, text) = common::post(&f, "admin-token", "/foxden/AuthProviders", &oidc).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let oidc: Value = serde_json::from_str(&text).expect("JSON");
    let by_name = json!({"ProviderId": oidc["Id"], "Username": "gina"});
    let (status, _) = common::post(&f, "admin-token", &path, &by_name).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "only LDAP looks names up");

    // Set with dashes and in capitals (UpdatePolicy), with no identity:
    // unlinking still gives erin her local password back.
    sqlx::query("UPDATE users SET authentication_provider_id = $2 WHERE id = $1")
        .bind(erin)
        .bind(id.to_uppercase())
        .execute(f.state.database.pool())
        .await
        .expect("set");
    let unlink = format!("{path}/{id}");
    let new_pw = json!({"NewPw": "fresh"});
    let (status, _) = common::send(&f, Method::DELETE, "admin-token", &unlink, Some(&new_pw)).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(
        provider_of(&f, erin).await,
        foxden_auth::DEFAULT_AUTHENTICATION_PROVIDER
    );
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

#[foxden_test_database::test]
async fn a_provider_is_tested(pool: PgPool) {
    let f = common::fixture(pool).await;
    let served = Directory {
        entries: vec![Entry::new(
            "uid=gina,ou=people,dc=example",
            "gina-pw",
            &[
                ("uid", "gina"),
                ("entryUUID", "s-gina"),
                ("memberOf", "cn=media,dc=example"),
            ],
        )],
        anonymous_search: true,
        ..Directory::default()
    }
    .serve()
    .await;
    let test = |id: &str| format!("/foxden/AuthProviders/{id}/Test");
    let id = provider(&f, &served.url).await;
    let (status, text) = common::post(&f, "admin-token", &test(&id), &json!({})).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let answer: Value = serde_json::from_str(&text).expect("JSON");
    assert_eq!(answer["Success"], true, "{text}");
    let (_, text) = common::post(&f, "admin-token", &test(&id), &json!({"Username": "gina"})).await;
    let answer: Value = serde_json::from_str(&text).expect("JSON");
    assert_eq!(answer["Entry"]["Subject"], "s-gina", "{text}");
    assert_eq!(answer["Entry"]["Groups"][0], "cn=media,dc=example");
    let (_, text) = common::post(
        &f,
        "admin-token",
        &test(&id),
        &json!({"Username": "nobody"}),
    )
    .await;
    assert!(text.contains("\"Success\":false"), "{text}");

    let down = provider(&f, "ldap://127.0.0.1:1").await;
    let (_, text) = common::post(&f, "admin-token", &test(&down), &json!({})).await;
    assert!(text.contains("\"Success\":false"), "{text}");
    let elsewhere = json!({
        "Kind": "Ldap",
        "Name": "Elsewhere",
        "Settings": {"Url": served.url, "AllowPlaintext": true, "BaseDn": "dc=other"},
    });
    let (_, text) = common::post(&f, "admin-token", "/foxden/AuthProviders", &elsewhere).await;
    let elsewhere: Value = serde_json::from_str(&text).expect("JSON");
    let (_, text) = common::post(
        &f,
        "admin-token",
        &test(elsewhere["Id"].as_str().expect("id")),
        &json!({}),
    )
    .await;
    assert!(text.contains("base DN"), "{text}");
    let (status, _) = common::post(&f, "erin-token", &test(&id), &json!({})).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let unknown = uuid::Uuid::new_v4().simple().to_string();
    let (status, _) = common::post(&f, "admin-token", &test(&unknown), &json!({})).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
