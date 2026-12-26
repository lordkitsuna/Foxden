//! `page_guard` is the web client's only check of a form's origin: every
//! page that takes a form refuses one posted from another site, signed
//! in or not.

use axum::body::Body;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use sqlx::PgPool;
use tower::ServiceExt;

use crate::web_pages::Fixture;
use crate::web_pages::fixture;
use crate::web_pages::send;
use crate::web_pages::send_from;
use crate::web_pages::sign_in_erin;

#[foxden_test_database::test]
async fn forms_from_other_sites_are_refused(pool: PgPool) {
    let f = fixture(pool).await;
    let erin = sign_in_erin(&f).await;
    let heat = f.heat_id();
    let pages = [
        "/web/wizard/1".to_owned(),
        "/web/login".to_owned(),
        "/web/login/forgot-password".to_owned(),
        "/web/settings/display".to_owned(),
        "/web/settings/home".to_owned(),
        "/web/settings/playback".to_owned(),
        "/web/settings/quick-connect".to_owned(),
        "/web/settings/subtitles".to_owned(),
        "/web/dashboard/settings".to_owned(),
        "/web/dashboard/branding".to_owned(),
        "/web/dashboard/networking".to_owned(),
        "/web/dashboard/users/add".to_owned(),
        format!("/web/item/{heat}/images"),
        format!("/web/item/{heat}/edit"),
        "/web/add/playlist".to_owned(),
        "/web/delete".to_owned(),
        "/web/refresh".to_owned(),
    ];
    for page in &pages {
        for site in ["cross-site", "same-site"] {
            for cookie in [None, Some(erin.as_str())] {
                let response = send_from(&f, "POST", page, cookie, Some("a=b"), site).await;
                assert_eq!(
                    response.status(),
                    StatusCode::FORBIDDEN,
                    "{page} from a {site} page, signed in: {}",
                    cookie.is_some()
                );
            }
        }
    }
    // The client's own pages get past the guard.
    let own = send(
        &f,
        "POST",
        "/web/settings/display",
        Some(&erin),
        Some("a=b"),
    )
    .await;
    assert_ne!(own.status(), StatusCode::FORBIDDEN);
}

/// A form posted to the display settings as `cookie` with only the
/// browser headers `headers` (no `Sec-Fetch-Site`); the answer's status.
async fn post_without_fetch_metadata(
    f: &Fixture,
    cookie: &str,
    headers: &[(&'static str, &'static str)],
) -> StatusCode {
    let mut request = Request::post("/web/settings/display")
        .header(header::HOST, "media.example:8096")
        .header(header::COOKIE, cookie)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let request = request.body(Body::from("a=b")).expect("request");
    let response = f.app.clone().oneshot(request).await.expect("infallible");
    response.status()
}

#[foxden_test_database::test]
async fn browsers_without_fetch_metadata_must_name_the_origin(pool: PgPool) {
    let f = fixture(pool).await;
    let erin = sign_in_erin(&f).await;
    let neither = post_without_fetch_metadata(&f, &erin, &[]).await;
    assert_eq!(neither, StatusCode::FORBIDDEN, "neither header");
    let sibling = [("origin", "http://other.media.example:8096")];
    assert_eq!(
        post_without_fetch_metadata(&f, &erin, &sibling).await,
        StatusCode::FORBIDDEN,
        "a sibling subdomain"
    );
    let own = [("origin", "http://media.example:8096")];
    assert_ne!(
        post_without_fetch_metadata(&f, &erin, &own).await,
        StatusCode::FORBIDDEN,
        "the client's own origin"
    );
}
