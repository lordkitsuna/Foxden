//! P19.3e: the dashboard's sign-in provider pages and a user's Sign-in
//! tab (ADR 0063).

use axum::http::StatusCode;
use foxden_test_ldap::Directory;
use foxden_test_ldap::Entry;
use sqlx::PgPool;
use uuid::Uuid;

use crate::web_pages::Fixture;
use crate::web_pages::api_json;
use crate::web_pages::fixture;
use crate::web_pages::location;
use crate::web_pages::page_text;
use crate::web_pages::send;
use crate::web_pages::send_from;
use crate::web_pages::sign_in_erin;
use crate::web_pages::text;

/// `value` form-encoded.
fn encoded(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

async fn administrator(f: &Fixture, pool: &PgPool) -> String {
    sqlx::query("UPDATE users SET is_administrator = true WHERE username = 'erin'")
        .execute(pool)
        .await
        .expect("administrator");
    sign_in_erin(f).await
}

#[foxden_test_database::test]
async fn providers_are_added_tested_and_linked(pool: PgPool) {
    let f = fixture(pool.clone()).await;
    let page = "/web/dashboard/signin";
    let user = sign_in_erin(&f).await;
    let refused = send(&f, "GET", page, Some(&user), None).await;
    assert_eq!(
        refused.status(),
        StatusCode::FORBIDDEN,
        "for administrators"
    );
    let cookie = administrator(&f, &pool).await;
    let shown = page_text(&f, &cookie, page).await;
    assert!(shown.contains("Add LDAP directory"), "{shown}");

    let served = Directory {
        entries: vec![Entry::new(
            "uid=gina,ou=people,dc=example",
            "gina-pw",
            &[("uid", "gina"), ("entryUUID", "s-gina")],
        )],
        anonymous_search: true,
        ..Directory::default()
    }
    .serve()
    .await;
    let settings = format!(
        "Url={}&AllowPlaintext=on&BaseDn=dc%3Dexample&UserFilter={}&UsernameAttribute=uid&SubjectAttribute=entryUUID",
        encoded(&served.url),
        encoded("(uid={username})"),
    );
    let new = format!("{page}/new/ldap");
    let blank = format!(
        "name=Office&{}",
        settings.replace("BaseDn=dc%3Dexample", "BaseDn=")
    );
    let answer = send(&f, "POST", &new, Some(&cookie), Some(&blank)).await;
    assert_eq!(answer.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let kept = text(answer).await;
    assert!(kept.contains("The settings were not saved"), "{kept}");
    assert!(
        kept.contains(r#"value="Office""#),
        "the form as posted: {kept}"
    );

    let form = format!("name=%3Cb%3EOffice&enabled=on&secret=&{settings}");
    let created = send(&f, "POST", &new, Some(&cookie), Some(&form)).await;
    let back = location(&created).to_owned();
    let id = back
        .strip_prefix("/web/dashboard/signin/")
        .and_then(|rest| rest.strip_suffix("?saved=1"))
        .expect("the new provider's page")
        .to_owned();
    let shown = page_text(&f, &cookie, &back).await;
    assert!(shown.contains("Settings saved"), "{shown}");
    assert!(!shown.contains("<b>Office"), "names are escaped");
    let provider = api_json(&f, &cookie, &format!("/foxden/AuthProviders/{id}")).await;
    assert_eq!(provider["Enabled"], true);
    assert_eq!(provider["Settings"]["AllowPlaintext"], true);

    let provider_page = format!("{page}/{id}");
    let tested = send(
        &f,
        "POST",
        &provider_page,
        Some(&cookie),
        Some("test=true&username=gina"),
    )
    .await;
    let tested = text(tested).await;
    assert!(tested.contains("s-gina"), "{tested}");
    let connected = text(
        send(
            &f,
            "POST",
            &provider_page,
            Some(&cookie),
            Some("test=true&username="),
        )
        .await,
    )
    .await;
    assert!(connected.contains("The directory answered"), "{connected}");
    let renamed = format!("name=Office&enabled=on&{settings}");
    let saved = send(&f, "POST", &provider_page, Some(&cookie), Some(&renamed)).await;
    assert_eq!(location(&saved), format!("{provider_page}?saved=1"));
    let elsewhere = send_from(
        &f,
        "POST",
        &provider_page,
        Some(&cookie),
        Some(&renamed),
        "cross-site",
    )
    .await;
    assert_eq!(
        elsewhere.status(),
        StatusCode::FORBIDDEN,
        "not from another site"
    );

    // A user's Sign-in tab links them by their directory name.
    let other = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, username, normalized_username, authentication_provider_id,
                            password_reset_provider_id)
         VALUES ($1, 'dirk', 'DIRK', $2, 'Default')",
    )
    .bind(other)
    .bind(foxden_auth::DEFAULT_AUTHENTICATION_PROVIDER)
    .execute(&pool)
    .await
    .expect("another user");
    let tab = format!("/web/dashboard/users/{}/signin", other.simple());
    let shown = page_text(&f, &cookie, &tab).await;
    assert!(
        shown.contains("Not linked to any sign-in provider"),
        "{shown}"
    );
    let link = format!("provider={id}&username=nobody&link=true");
    let refused = send(&f, "POST", &tab, Some(&cookie), Some(&link)).await;
    assert_eq!(location(&refused), format!("{tab}?saved=link-refused"));
    let link = format!("provider={id}&username=gina&link=true");
    let linked = send(&f, "POST", &tab, Some(&cookie), Some(&link)).await;
    assert_eq!(location(&linked), format!("{tab}?saved=linked"));
    let shown = page_text(&f, &cookie, &tab).await;
    assert!(shown.contains("s-gina"), "{shown}");
    let password_tab = format!("/web/dashboard/users/{}/password", other.simple());
    let shown = page_text(&f, &cookie, &password_tab).await;
    assert!(shown.contains("keeps their password"), "{shown}");
    let mismatch = format!("unlink={id}&new=a&confirm=b");
    let answer = send(&f, "POST", &tab, Some(&cookie), Some(&mismatch)).await;
    assert_eq!(location(&answer), format!("{tab}?saved=mismatch"));
    let unlink = format!("unlink={id}&new=fresh-pw&confirm=fresh-pw");
    let answer = send(&f, "POST", &tab, Some(&cookie), Some(&unlink)).await;
    assert_eq!(location(&answer), format!("{tab}?saved=unlinked"));

    // A user the provider keeps the password of, with none of their own,
    // is given one when it is turned off: shown once, in place.
    sqlx::query(
        "UPDATE users SET authentication_provider_id = $2, password_hash = NULL WHERE id = $1",
    )
    .bind(other)
    .bind(&id)
    .execute(&pool)
    .await
    .expect("dirk signs in through it");
    let disabled = send(
        &f,
        "POST",
        &format!("{provider_page}/disable"),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(disabled.status(), StatusCode::OK, "shown, not sent on");
    let shown = text(disabled).await;
    assert!(
        shown.contains("pass them on") && shown.contains("<td>dirk</td>"),
        "{shown}"
    );
    let hash: Option<String> = sqlx::query_scalar("SELECT password_hash FROM users WHERE id = $1")
        .bind(other)
        .fetch_one(&pool)
        .await
        .expect("dirk");
    assert!(hash.is_some(), "a local password now");
    let shown = page_text(&f, &cookie, page).await;
    assert!(!shown.contains("pass them on"), "shown once: {shown}");
    assert!(
        shown.contains(&format!(r#"action="web/dashboard/signin/{id}/enable""#)),
        "{shown}"
    );
    let deleted = send(
        &f,
        "POST",
        &format!("{provider_page}/delete"),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(location(&deleted), page);
    assert_eq!(
        api_json(&f, &cookie, "/foxden/AuthProviders").await,
        serde_json::json!([])
    );
}

#[foxden_test_database::test]
async fn an_oidc_provider_round_trips_and_keeps_its_secret(pool: PgPool) {
    let f = fixture(pool.clone()).await;
    let page = "/web/dashboard/signin";
    let user = sign_in_erin(&f).await;
    let new = format!("{page}/new/oidc");
    let form = "name=Sso&enabled=on&Issuer=https%3A%2F%2Fsso.example&ClientId=jf&RedirectUri=https%3A%2F%2Fmedia.example%2Fweb%2Flogin%2Foidc%2Fcallback&Scopes=openid+profile++email&UsernameClaim=preferred_username&GroupsClaim=groups&secret=s3cret";
    let refused = send(&f, "POST", &new, Some(&user), Some(form)).await;
    assert_eq!(
        refused.status(),
        StatusCode::FORBIDDEN,
        "for administrators"
    );
    let cookie = administrator(&f, &pool).await;
    let created = send(&f, "POST", &new, Some(&cookie), Some(form)).await;
    let back = location(&created).to_owned();
    let id = back
        .strip_prefix("/web/dashboard/signin/")
        .and_then(|rest| rest.strip_suffix("?saved=1"))
        .expect("the new provider's page")
        .to_owned();
    let api = format!("/foxden/AuthProviders/{id}");
    let stored = api_json(&f, &cookie, &api).await;
    assert_eq!(
        stored["Settings"]["Scopes"],
        serde_json::json!(["openid", "profile", "email"])
    );
    assert_eq!(stored["HasSecret"], true);
    let shown = page_text(&f, &cookie, &back).await;
    assert!(shown.contains(r#"value="openid profile email""#), "{shown}");
    assert!(!shown.contains("s3cret"), "the secret is never shown");

    // Left blank the secret is kept; switches left out are off.
    let provider_page = format!("{page}/{id}");
    let kept = "name=Sso&Issuer=https%3A%2F%2Fsso.example&ClientId=jf&RedirectUri=https%3A%2F%2Fmedia.example%2Fweb%2Flogin%2Foidc%2Fcallback&Scopes=openid&UsernameClaim=preferred_username&GroupsClaim=groups&secret=";
    let saved = send(&f, "POST", &provider_page, Some(&cookie), Some(kept)).await;
    assert_eq!(location(&saved), format!("{provider_page}?saved=1"));
    let stored = api_json(&f, &cookie, &api).await;
    assert_eq!(
        (stored["HasSecret"].clone(), stored["Enabled"].clone()),
        (true.into(), false.into())
    );
    let cleared = format!("{kept}&clear-secret=on");
    let saved = send(&f, "POST", &provider_page, Some(&cookie), Some(&cleared)).await;
    assert_eq!(location(&saved), format!("{provider_page}?saved=1"));
    assert_eq!(api_json(&f, &cookie, &api).await["HasSecret"], false);
    let tested =
        text(send(&f, "POST", &provider_page, Some(&cookie), Some("test=true")).await).await;
    assert!(tested.contains("The test failed"), "{tested}");
    assert!(
        !tested.contains(r#"name="username""#),
        "no name to look up: {tested}"
    );

    // A refused edit keeps the stored name as the title.
    let blank = "name=&Issuer=https%3A%2F%2Fsso.example&ClientId=jf&RedirectUri=https%3A%2F%2Fmedia.example%2Fweb%2Flogin%2Foidc%2Fcallback";
    let answer = text(send(&f, "POST", &provider_page, Some(&cookie), Some(blank)).await).await;
    assert!(answer.contains("<title>Sso"), "{answer}");
    assert!(answer.contains("enter it again"), "{answer}");

    let unknown = send(
        &f,
        "POST",
        &format!("{provider_page}/nothing"),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
    let elsewhere = send_from(
        &f,
        "POST",
        &format!("{provider_page}/disable"),
        Some(&cookie),
        None,
        "cross-site",
    )
    .await;
    assert_eq!(elsewhere.status(), StatusCode::FORBIDDEN);
    let tab = format!("/web/dashboard/users/{}/signin", Uuid::new_v4().simple());
    let bad = send(
        &f,
        "POST",
        &tab,
        Some(&cookie),
        Some("unlink=..%2F..&new=a&confirm=a"),
    )
    .await;
    assert_eq!(
        location(&bad),
        format!("{tab}?saved=unlink-refused"),
        "not a provider id"
    );
}
