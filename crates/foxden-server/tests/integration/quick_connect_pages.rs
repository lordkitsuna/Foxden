//! P19.3h: approving a Quick Connect code from the web client's settings,
//! the way into other apps for people who sign in through OpenID Connect.

use axum::body;
use axum::body::Body;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use serde_json::Value;
use sqlx::PgPool;
use tower::ServiceExt;

use crate::web_pages::Fixture;
use crate::web_pages::fixture;
use crate::web_pages::location;
use crate::web_pages::page_text;
use crate::web_pages::send;
use crate::web_pages::send_from;
use crate::web_pages::sign_in_erin;

const TV: &str =
    r#"MediaBrowser Client="TV App", Device="Living Room", DeviceId="tv-1", Version="1""#;

/// A Quick Connect request from the TV app.
struct Initiated {
    code: String,
    secret: String,
}

async fn initiate(f: &Fixture) -> Initiated {
    let request = Request::builder()
        .method("POST")
        .uri("/QuickConnect/Initiate")
        .header(header::AUTHORIZATION, TV)
        .body(Body::empty())
        .expect("request");
    let response = f.app.clone().oneshot(request).await.expect("infallible");
    let bytes = body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    let answer: Value = serde_json::from_slice(&bytes).expect("JSON");
    let field = |name: &str| answer[name].as_str().expect(name).to_owned();
    Initiated {
        code: field("Code"),
        secret: field("Secret"),
    }
}

#[foxden_test_database::test]
async fn a_user_approves_a_quick_connect_code(pool: PgPool) {
    let f = fixture(pool).await;
    let erin = sign_in_erin(&f).await;
    let page = "/web/settings/quick-connect";
    let shown = page_text(&f, &erin, page).await;
    assert!(shown.contains("Quick Connect code"), "{shown}");

    let Initiated { code, secret } = initiate(&f).await;
    let form = format!("code={code}");
    for site in ["cross-site", "same-site"] {
        let forged = send_from(&f, "POST", page, Some(&erin), Some(&form), site).await;
        assert_eq!(forged.status(), StatusCode::FORBIDDEN, "{site}");
    }
    let invalid = send(&f, "POST", page, Some(&erin), Some("code=12%2634")).await;
    assert_eq!(
        location(&invalid),
        "/web/settings/quick-connect?done=invalid"
    );
    let unknown = send(&f, "POST", page, Some(&erin), Some("code=000000x")).await;
    assert_eq!(
        location(&unknown),
        "/web/settings/quick-connect?done=unknown"
    );

    let approved = send(&f, "POST", page, Some(&erin), Some(&form)).await;
    assert_eq!(
        location(&approved),
        "/web/settings/quick-connect?done=approved"
    );
    let shown = page_text(&f, &erin, "/web/settings/quick-connect?done=approved").await;
    assert!(shown.contains("successfully authenticated"), "{shown}");
    let again = send(&f, "POST", page, Some(&erin), Some(&form)).await;
    assert_eq!(location(&again), "/web/settings/quick-connect?done=already");

    // The TV app is signed in as erin.
    let connect = Request::builder()
        .uri(format!("/QuickConnect/Connect?secret={secret}"))
        .body(Body::empty())
        .expect("request");
    let response = f.app.clone().oneshot(connect).await.expect("infallible");
    let bytes = body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    let state: Value = serde_json::from_slice(&bytes).expect("JSON");
    assert_eq!(state["Authenticated"], true, "{state}");
}

#[foxden_test_database::test]
async fn quick_connect_turned_off_is_said_so(pool: PgPool) {
    let f = fixture(pool).await;
    let erin = sign_in_erin(&f).await;
    let mut server = (*f.config.server()).clone();
    server.quick_connect_available = false;
    f.config.save_server(server).expect("save");
    let page = "/web/settings/quick-connect";
    let shown = page_text(&f, &erin, page).await;
    assert!(shown.contains("Quick Connect is not active"), "{shown}");
    assert!(!shown.contains(r#"name="code""#), "no form: {shown}");
    let posted = send(&f, "POST", page, Some(&erin), Some("code=123456")).await;
    assert_eq!(
        location(&posted),
        "/web/settings/quick-connect?done=disabled"
    );
}
