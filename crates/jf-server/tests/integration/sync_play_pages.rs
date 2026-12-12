//! The web client's SyncPlay page (`/web/syncplay`): creating, listing,
//! joining and leaving groups, "Watch together" on an item, and the
//! SyncPlay bar on every page while the browser is in a group.

use axum::http::StatusCode;
use axum::http::header;
use axum::response::Response;
use sqlx::PgPool;

use crate::web_pages;
use crate::web_pages::Fixture;

/// The browser's cookies after signing in as erin.
async fn signed_in(f: &Fixture) -> String {
    let response = web_pages::send(
        f,
        "POST",
        "/web/login",
        None,
        Some("username=erin&password=secret"),
    )
    .await;
    set_cookies(&response).join("; ")
}

/// The `name=value` parts of the response's `Set-Cookie` headers.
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

/// The group cookie the response sets (empty when cleared).
fn group_cookie(response: &Response) -> String {
    set_cookies(response)
        .into_iter()
        .find_map(|pair| pair.strip_prefix("jf-syncplay=").map(str::to_owned))
        .expect("the group cookie")
}

#[jf_test_database::test]
async fn groups_from_the_page_and_items(pool: PgPool) {
    let f = web_pages::fixture(pool).await;
    let cookie = signed_in(&f).await;
    let page = web_pages::page_text(&f, &cookie, "/web/syncplay").await;
    for expected in [
        "Join a group",
        "No groups available",
        "value=\"erin's group\"",
        "action=\"web/syncplay/new\"",
    ] {
        assert!(page.contains(expected), "{expected}: {page}");
    }
    assert!(
        !page.contains("sync-play-bar\" hidden") && !page.contains("SyncPlayBar"),
        "no bar outside a group"
    );

    let created = web_pages::send(
        &f,
        "POST",
        "/web/syncplay/new",
        Some(&cookie),
        Some("name=Film+night"),
    )
    .await;
    assert_eq!(created.status(), StatusCode::SEE_OTHER);
    assert_eq!(web_pages::location(&created), "/web/syncplay");
    let group = group_cookie(&created);
    assert_eq!(group.len(), 32, "a group id: {group}");
    let in_group = format!("{cookie}; jf-syncplay={group}");
    let page = web_pages::page_text(&f, &in_group, "/web/syncplay").await;
    for expected in [
        "Film night",
        "erin",
        "action=\"web/syncplay/leave\"",
        "SyncPlayBar",
    ] {
        assert!(page.contains(expected), "{expected}: {page}");
    }

    // Any page carries the bar while the browser is in the group.
    let home = web_pages::page_text(&f, &in_group, "/web/").await;
    assert!(home.contains("SyncPlayBar"), "{home}");

    let joined = web_pages::send(
        &f,
        "POST",
        "/web/syncplay/join",
        Some(&cookie),
        Some("group=not-a-group"),
    )
    .await;
    assert_eq!(joined.status(), StatusCode::BAD_REQUEST);
    let joined = web_pages::send(
        &f,
        "POST",
        "/web/syncplay/join",
        Some(&cookie),
        Some(&format!("group={group}")),
    )
    .await;
    assert_eq!(group_cookie(&joined), group, "the bar joins it");

    let left = web_pages::send(&f, "POST", "/web/syncplay/leave", Some(&in_group), None).await;
    assert_eq!(web_pages::location(&left), "/web/syncplay");
    assert_eq!(group_cookie(&left), "", "forgotten");
    let page = web_pages::page_text(&f, &cookie, "/web/syncplay").await;
    assert!(
        page.contains("No groups available"),
        "the empty group is gone: {page}"
    );
}

#[jf_test_database::test]
async fn watch_together_starts_a_group_on_the_item(pool: PgPool) {
    let f = web_pages::fixture(pool).await;
    let cookie = signed_in(&f).await;
    let id = f.heat_id();
    let item = web_pages::page_text(&f, &cookie, &format!("/web/item/{id}")).await;
    assert!(
        item.contains(&format!("action=\"web/item/{id}/together\"")),
        "{item}"
    );
    assert!(item.contains("Watch together"), "{item}");

    let together = web_pages::send(
        &f,
        "POST",
        &format!("/web/item/{id}/together"),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(together.status(), StatusCode::SEE_OTHER);
    assert_eq!(web_pages::location(&together), format!("/web/item/{id}"));
    let group = group_cookie(&together);
    let page = web_pages::page_text(
        &f,
        &format!("{cookie}; jf-syncplay={group}"),
        "/web/syncplay",
    )
    .await;
    assert!(
        page.contains("<strong>erin's group</strong>"),
        "named after the user: {page}"
    );

    let folder = f.movies_id();
    let nothing = web_pages::send(
        &f,
        "POST",
        &format!("/web/item/{folder}/together"),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(
        nothing.status(),
        StatusCode::BAD_REQUEST,
        "a library is no queue"
    );
}

/// An album offers "Listen together": the group gets its tracks, and the
/// music player is on every page of the group's.
#[jf_test_database::test]
async fn listen_together_starts_a_group_on_an_album(pool: PgPool) {
    let f = web_pages::fixture(pool).await;
    let cookie = signed_in(&f).await;
    let id = web_pages::save_album(&f)
        .await
        .as_uuid()
        .simple()
        .to_string();
    let item = web_pages::page_text(&f, &cookie, &format!("/web/item/{id}")).await;
    assert!(item.contains("Listen together"), "{item}");
    assert!(!item.contains("Watch together"), "{item}");

    let together = web_pages::send(
        &f,
        "POST",
        &format!("/web/item/{id}/together"),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(together.status(), StatusCode::SEE_OTHER);
    let group = group_cookie(&together);
    let page = web_pages::page_text(&f, &format!("{cookie}; jf-syncplay={group}"), "/web/").await;
    assert!(
        page.contains("class=\"music-bar\""),
        "the music player: {page}"
    );
}
