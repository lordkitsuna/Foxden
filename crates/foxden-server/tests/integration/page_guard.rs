//! `page_guard` is the web client's only check of a form's origin: every
//! page that takes a form refuses one posted from another site, signed
//! in or not.

use axum::http::StatusCode;
use sqlx::PgPool;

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
