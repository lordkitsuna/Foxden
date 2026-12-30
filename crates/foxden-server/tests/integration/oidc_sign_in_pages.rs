//! P19.3g: the web client's OpenID Connect sign-in (ADR 0063): a button
//! per provider, the trip to the provider and back, the token stored as a
//! password sign-in stores it.

use axum::http::StatusCode;
use axum::http::header;
use axum::response::Response;
use foxden_db::SignInProviderSettings;
use foxden_test_oidc::IdentityProvider;
use foxden_test_oidc::Served;
use foxden_test_oidc::Signing;
use foxden_test_oidc::Tamper;
use serde_json::json;
use sqlx::PgPool;

use crate::web_pages::Fixture;
use crate::web_pages::fixture;
use crate::web_pages::location;
use crate::web_pages::page_text;
use crate::web_pages::send;
use crate::web_pages::send_from;
use crate::web_pages::sign_in_erin;
use crate::web_pages::text;

const ORIGIN: &str = "http://media.example";

async fn provider(f: &Fixture) -> (Served, String) {
    let served = IdentityProvider {
        client_id: "jellyfin".to_owned(),
        client_secret: "client-secret".to_owned(),
        signing: Signing::Rs256,
        tamper: Tamper::Nothing,
        userinfo_only: Vec::new(),
    }
    .serve()
    .await;
    let settings = SignInProviderSettings {
        kind: "Oidc".to_owned(),
        name: "Company SSO".to_owned(),
        enabled: true,
        settings: json!({"Issuer": served.issuer, "ClientId": "jellyfin", "RedirectUri": format!("{ORIGIN}/web/login/oidc/callback"), "CreateUsers": true}),
        secret: Some("client-secret".to_owned()),
    };
    let created = f
        .database
        .sign_in_providers()
        .create(&settings)
        .await
        .expect("provider");
    (served, created.id.simple().to_string())
}

/// The `name=value` of each `Set-Cookie`.
fn set_cookies(response: &Response) -> Vec<String> {
    response
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .map(|value| {
            let text = value.to_str().expect("ASCII");
            text.split(';').next().expect("a pair").to_owned()
        })
        .collect()
}

#[foxden_test_database::test]
async fn a_button_signs_in_through_the_provider(pool: PgPool) {
    let f = fixture(pool).await;
    let (served, id) = provider(&f).await;
    let page = text(send(&f, "GET", "/web/login", None, None).await).await;
    assert!(page.contains("Sign in with Company SSO"), "{page}");
    assert!(
        page.contains(&format!(r#"action="web/login/oidc/{id}""#)),
        "{page}"
    );

    served.sign_in_as("s-gina", &json!({"preferred_username": "gina"}));
    let uri = format!("{ORIGIN}/web/login/oidc/{id}");
    let started = send(&f, "POST", &uri, None, Some("next=%2Fweb%2Ffavorites")).await;
    assert_eq!(started.status(), StatusCode::SEE_OTHER);
    let cookies = set_cookies(&started);
    assert!(
        cookies
            .iter()
            .any(|cookie| cookie.starts_with("foxden_oidc=")),
        "{cookies:?}"
    );
    assert!(
        cookies
            .iter()
            .any(|cookie| cookie.starts_with("foxden_device=")),
        "{cookies:?}"
    );
    let back = served.approve(location(&started)).expect("approved");
    let path = back.strip_prefix(ORIGIN).expect("our callback");
    assert!(path.starts_with("/web/login/oidc/callback?"), "{back}");

    // Another browser (no binding cookie) is refused.
    let elsewhere = send(&f, "GET", path, None, None).await;
    assert_eq!(elsewhere.status(), StatusCode::OK);
    let refused = text(elsewhere).await;
    assert!(refused.contains("The sign-in was refused"), "{refused}");

    // The browser that began it is signed in, once.
    served.sign_in_as("s-gina", &json!({"preferred_username": "gina"}));
    let started = send(&f, "POST", &uri, None, Some("next=%2Fweb%2Ffavorites")).await;
    let cookie = set_cookies(&started).join("; ");
    let back = served.approve(location(&started)).expect("approved");
    let path = back.strip_prefix(ORIGIN).expect("our callback");
    let signed_in = send(&f, "GET", path, Some(&cookie), None).await;
    assert_eq!(signed_in.status(), StatusCode::SEE_OTHER);
    assert_eq!(location(&signed_in), "/web/favorites");
    let cookies = set_cookies(&signed_in);
    assert!(
        cookies
            .iter()
            .any(|cookie| cookie.starts_with("foxden_token=") && cookie.len() > 9),
        "{cookies:?}"
    );
    assert!(
        cookies.contains(&"foxden_oidc=".to_owned()),
        "the binding is forgotten: {cookies:?}"
    );
    let again = send(&f, "GET", path, Some(&cookie), None).await;
    assert_eq!(again.status(), StatusCode::OK, "used once");
}

#[foxden_test_database::test]
async fn a_provider_error_shows_the_sign_in_page(pool: PgPool) {
    let f = fixture(pool).await;
    let page = send(
        &f,
        "GET",
        "/web/login/oidc/callback?error=access_denied&state=x",
        Some("foxden_oidc=abc"),
        None,
    )
    .await;
    assert_eq!(page.status(), StatusCode::OK);
    let page = text(page).await;
    assert!(page.contains("The sign-in was refused"), "{page}");
    let unknown = format!("{ORIGIN}/web/login/oidc/{}", uuid::Uuid::new_v4().simple());
    let page = text(send(&f, "POST", &unknown, None, Some("next=")).await).await;
    assert!(page.contains("The sign-in was refused"), "{page}");
}

/// A link given up at the provider returns to the sign-in settings,
/// not to a sign-in form for a user who is signed in.
#[foxden_test_database::test]
async fn a_link_given_up_at_the_provider_returns_to_the_settings(pool: PgPool) {
    let f = fixture(pool).await;
    let erin = sign_in_erin(&f).await;
    let cookie = format!("{erin}; foxden_oidc=abc; foxden_oidc_link=1");
    let back = send(
        &f,
        "GET",
        "/web/login/oidc/callback?error=access_denied&state=x",
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(back.status(), StatusCode::SEE_OTHER);
    assert_eq!(location(&back), "/web/settings/sign-in?done=refused");
    let cookies = set_cookies(&back);
    assert!(
        cookies.contains(&"foxden_oidc_link=".to_owned()),
        "the link is forgotten: {cookies:?}"
    );
}

#[foxden_test_database::test]
async fn a_user_links_their_account_from_their_settings(pool: PgPool) {
    let f = fixture(pool).await;
    let (served, id) = provider(&f).await;
    let erin = sign_in_erin(&f).await;
    let page = "/web/settings/sign-in";
    let shown = page_text(&f, &erin, page).await;
    assert!(shown.contains("Company SSO"), "{shown}");
    let link = format!("{ORIGIN}{page}/{id}/link");
    assert!(
        shown.contains(&format!(r#"action="web/settings/sign-in/{id}/link""#)),
        "{shown}"
    );

    let forged = send_from(
        &f,
        "POST",
        &link,
        Some(&erin),
        Some("password=secret"),
        "cross-site",
    )
    .await;
    assert_eq!(forged.status(), StatusCode::FORBIDDEN);

    served.sign_in_as("s-erin", &json!({"preferred_username": "someone"}));
    let wrong = send(&f, "POST", &link, Some(&erin), Some("password=guess")).await;
    assert_eq!(location(&wrong), "/web/settings/sign-in?done=password");
    let started = send(&f, "POST", &link, Some(&erin), Some("password=secret")).await;
    assert_eq!(started.status(), StatusCode::SEE_OTHER);
    let cookies = set_cookies(&started);
    assert!(
        cookies.contains(&"foxden_oidc_link=1".to_owned()),
        "{cookies:?}"
    );
    let binding = cookies
        .into_iter()
        .find(|cookie| cookie.starts_with("foxden_oidc="))
        .expect("binding");
    let back = served.approve(location(&started)).expect("approved");
    let path = back.strip_prefix(ORIGIN).expect("our callback");
    let cookie = format!("{erin}; {binding}");
    let linked = send(&f, "GET", path, Some(&cookie), None).await;
    assert_eq!(linked.status(), StatusCode::SEE_OTHER);
    assert_eq!(location(&linked), "/web/settings/sign-in?done=linked");
    let shown = page_text(&f, &erin, "/web/settings/sign-in?done=linked").await;
    assert!(shown.contains("Your account is linked."), "{shown}");
    assert!(shown.contains("<code>s-erin</code>"), "{shown}");
    assert!(
        shown.contains(&format!(r#"action="web/settings/sign-in/{id}/unlink""#)),
        "{shown}"
    );

    let unlink = format!("{page}/{id}/unlink");
    let unlinked = send(&f, "POST", &unlink, Some(&erin), None).await;
    assert_eq!(location(&unlinked), "/web/settings/sign-in?done=unlinked");
    let shown = page_text(&f, &erin, page).await;
    assert!(
        shown.contains(&format!(r#"action="web/settings/sign-in/{id}/link""#)),
        "{shown}"
    );
}

/// A user an OpenID Connect provider keeps the password of (as one made
/// at a first sign-in there) gets no link forms: they have no password to
/// confirm a link with, and the server would refuse it.
#[foxden_test_database::test]
async fn a_user_without_a_password_gets_no_link_form(pool: PgPool) {
    let f = fixture(pool.clone()).await;
    let (_keeper_served, keeper) = provider(&f).await;
    let (_other_served, other) = provider(&f).await;
    let erin = sign_in_erin(&f).await;
    let keeper_id = uuid::Uuid::parse_str(&keeper).expect("provider id");
    sqlx::query("UPDATE users SET authentication_provider_id = $1 WHERE username = 'erin'")
        .bind(keeper_id.to_string())
        .execute(&pool)
        .await
        .expect("kept by the provider");
    sqlx::query(
        "INSERT INTO user_identities (provider_id, subject, user_id)
         SELECT $1, 's-erin', id FROM users WHERE username = 'erin'",
    )
    .bind(keeper_id)
    .execute(&pool)
    .await
    .expect("linked");
    let shown = page_text(&f, &erin, "/web/settings/sign-in").await;
    assert!(
        !shown.contains(&format!(r#"action="web/settings/sign-in/{other}/link""#)),
        "no link form: {shown}"
    );
    assert!(
        shown.contains("have no password here to confirm a link with"),
        "{shown}"
    );
    assert!(shown.contains("<code>s-erin</code>"), "{shown}");
}
