//! The web client's SyncPlay page (`/web/syncplay`): creating, listing,
//! joining and leaving groups, "Watch together" on an item and its room
//! (`/web/syncplay/room/{id}`), and the SyncPlay bar on every page while
//! the browser is in a group.

use axum::http::StatusCode;
use axum::http::header;
use axum::response::Response;
use foxden_sync_play::GroupId;
use sqlx::PgPool;
use uuid::Uuid;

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
        .find_map(|pair| pair.strip_prefix("foxden-syncplay=").map(str::to_owned))
        .expect("the group cookie")
}

#[foxden_test_database::test]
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
    let in_group = format!("{cookie}; foxden-syncplay={group}");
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

#[foxden_test_database::test]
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
    let room = format!("/web/syncplay/room/{id}");
    assert_eq!(web_pages::location(&together), room, "into the room");
    let group = group_cookie(&together);
    let in_group = format!("{cookie}; foxden-syncplay={group}");
    let page = web_pages::page_text(&f, &in_group, "/web/syncplay").await;
    assert!(
        page.contains("<strong>erin's group</strong>"),
        "named after the user: {page}"
    );

    // The room: the player, the group's island with the guest links as
    // its children, whose forms replace only their part and come back.
    let page = web_pages::page_text(&f, &in_group, &room).await;
    for expected in [
        "class=\"room\"",
        "VideoPlayer",
        "SyncPlayRoom",
        "erin's group",
        "id=\"room-links\"",
        "data-part=\"room-links\"",
        &format!("name=\"back\" value=\"syncplay/room/{id}\""),
    ] {
        assert!(page.contains(expected), "{expected}: {page}");
    }
    let made = web_pages::send(
        &f,
        "POST",
        "/web/syncplay/links",
        Some(&in_group),
        Some(&format!("max_guests=10&hours=24&back=syncplay/room/{id}")),
    )
    .await;
    assert_eq!(web_pages::location(&made), room, "back to the room");
    let elsewhere = web_pages::send(
        &f,
        "POST",
        "/web/syncplay/links",
        Some(&in_group),
        Some("max_guests=10&hours=24&back=https://example.com/"),
    )
    .await;
    assert_eq!(
        web_pages::location(&elsewhere),
        "/web/syncplay",
        "nowhere but a room"
    );
    let outside = web_pages::send(&f, "GET", &room, Some(&cookie), None).await;
    assert_eq!(
        web_pages::location(&outside),
        format!("/web/item/{id}"),
        "no group: the item's page"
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

/// The items of the group `group` (its cookie value) in playing order,
/// and the playing entry's index.
fn group_queue(f: &Fixture, group: &str) -> (Vec<String>, Option<usize>) {
    let id = GroupId::from_uuid(group.parse::<Uuid>().expect("a group id"));
    f.sync_play.read(|groups| {
        let queue = groups.get(id).expect("the group").queue();
        let items = queue
            .entries()
            .iter()
            .map(|entry| entry.item_id.as_uuid().simple().to_string())
            .collect();
        (items, queue.playing_index())
    })
}

/// Cards' "⋯" menus, the item page and the selection bar put items into
/// the group's queue: after the playing entry or at the end; a group
/// with nothing playing starts them.
#[foxden_test_database::test]
async fn items_join_the_groups_queue(pool: PgPool) {
    let f = web_pages::fixture(pool).await;
    let cookie = signed_in(&f).await;
    let id = f.heat_id();
    let queue = |mode: &str| format!("id={id}&mode={mode}&next=%2Fweb%2Ffavorites");

    let outside = web_pages::send(
        &f,
        "POST",
        "/web/items/queue",
        Some(&cookie),
        Some(&queue("add")),
    )
    .await;
    assert_eq!(
        web_pages::location(&outside),
        "/web/syncplay",
        "no group to queue in"
    );

    let created = web_pages::send(
        &f,
        "POST",
        "/web/syncplay/new",
        Some(&cookie),
        Some("name=Film+night"),
    )
    .await;
    let group = group_cookie(&created);
    let in_group = format!("{cookie}; foxden-syncplay={group}");
    let item = web_pages::page_text(&f, &in_group, &format!("/web/item/{id}")).await;
    assert!(
        item.contains("id=\"item-more-menu\""),
        "the item page's menu: {item}"
    );
    assert!(item.contains("id=\"item-menu\""), "the cards' menu: {item}");

    let started = web_pages::send(
        &f,
        "POST",
        "/web/items/queue",
        Some(&in_group),
        Some(&queue("add")),
    )
    .await;
    assert_eq!(started.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        web_pages::location(&started),
        "/web/favorites",
        "back to the page"
    );
    assert_eq!(
        group_queue(&f, &group),
        (vec![id.clone()], Some(0)),
        "an idle group starts it"
    );

    web_pages::send(
        &f,
        "POST",
        "/web/items/queue",
        Some(&in_group),
        Some(&queue("add")),
    )
    .await;
    web_pages::send(
        &f,
        "POST",
        "/web/items/queue",
        Some(&in_group),
        Some(&queue("next")),
    )
    .await;
    let (items, playing) = group_queue(&f, &group);
    assert_eq!(
        (items.len(), playing),
        (3, Some(0)),
        "queued behind the playing entry"
    );

    let bad = web_pages::send(
        &f,
        "POST",
        "/web/items/queue",
        Some(&in_group),
        Some(&queue("now")),
    )
    .await;
    assert_eq!(bad.status(), StatusCode::BAD_REQUEST);
    let folder = f.movies_id();
    let nothing = web_pages::send(
        &f,
        "POST",
        "/web/items/queue",
        Some(&in_group),
        Some(&format!("id={folder}&mode=add")),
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
#[foxden_test_database::test]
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
    assert_eq!(
        item.matches("Watch together").count(),
        1,
        "only the cards' shared menu has it: {item}"
    );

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
    let page =
        web_pages::page_text(&f, &format!("{cookie}; foxden-syncplay={group}"), "/web/").await;
    assert!(
        page.contains("class=\"music-bar\""),
        "the music player: {page}"
    );
}

/// The code of the first guest link on `page`.
fn link_code(page: &str) -> String {
    let start = page.find("/web/guest/").expect("a guest link") + "/web/guest/".len();
    page[start..start + 32].to_owned()
}

#[foxden_test_database::test]
async fn guests_come_in_through_a_link(pool: PgPool) {
    let f = web_pages::fixture(pool).await;
    let cookie = signed_in(&f).await;
    let created = web_pages::send(
        &f,
        "POST",
        "/web/syncplay/new",
        Some(&cookie),
        Some("name=Film+night"),
    )
    .await;
    let group = group_cookie(&created);
    let in_group = format!("{cookie}; foxden-syncplay={group}");
    let page = web_pages::page_text(&f, &in_group, "/web/syncplay").await;
    assert!(
        page.contains("action=\"web/syncplay/links\""),
        "the link form: {page}"
    );
    let made = web_pages::send(
        &f,
        "POST",
        "/web/syncplay/links",
        Some(&in_group),
        Some("max_guests=10&hours=24&control=on"),
    )
    .await;
    assert_eq!(web_pages::location(&made), "/web/syncplay");
    let page = web_pages::page_text(&f, &in_group, "/web/syncplay").await;
    for expected in ["Guests control playback", "Guests: 0", "Ends in 23 h"] {
        assert!(page.contains(expected), "{expected}: {page}");
    }
    let code = link_code(&page);

    // Someone without an account opens the link and comes in.
    let invite = web_pages::send(&f, "GET", &format!("/web/guest/{code}"), None, None).await;
    let invite = web_pages::text(invite).await;
    for expected in [
        "Film night",
        "name=\"name\"",
        "You can play, pause and seek",
    ] {
        assert!(invite.contains(expected), "{expected}: {invite}");
    }
    let came = web_pages::send(
        &f,
        "POST",
        &format!("/web/guest/{code}"),
        None,
        Some("name=Gus"),
    )
    .await;
    assert_eq!(web_pages::location(&came), "/web/guest/watch");
    let guest = set_cookies(&came).join("; ");
    assert!(
        guest.contains("foxden_guest=1") && guest.contains(&format!("foxden-syncplay={group}")),
        "{guest}"
    );
    let watch = web_pages::page_text(&f, &guest, "/web/guest/watch").await;
    for expected in ["Film night", "SyncPlayBar", "web/guest/leave"] {
        assert!(watch.contains(expected), "{expected}: {watch}");
    }
    assert!(
        !watch.contains("data-remote"),
        "no other client controls a guest"
    );
    let elsewhere = web_pages::send(&f, "GET", "/web/", Some(&guest), None).await;
    assert_eq!(web_pages::location(&elsewhere), "/web/guest/watch");

    let left = web_pages::send(&f, "POST", "/web/guest/leave", Some(&guest), None).await;
    assert_eq!(web_pages::location(&left), "/web/guest/left");
    assert!(
        set_cookies(&left).contains(&"foxden_guest=".to_owned()),
        "forgotten"
    );

    // A signed-in browser that comes in as a guest is signed out first:
    // its cookies are replaced, and its session goes with them.
    let other = signed_in(&f).await;
    let to_login = |response: &Response| {
        response
            .headers()
            .get(header::LOCATION)
            .and_then(|location| location.to_str().ok())
            .is_some_and(|location| location.contains("login"))
    };
    let before = web_pages::send(&f, "GET", "/web/", Some(&other), None).await;
    assert!(!to_login(&before), "signed in before");
    let came = web_pages::send(
        &f,
        "POST",
        &format!("/web/guest/{code}"),
        Some(&other),
        Some("name=Ann"),
    )
    .await;
    assert_eq!(web_pages::location(&came), "/web/guest/watch");
    let after = web_pages::send(&f, "GET", "/web/", Some(&other), None).await;
    assert!(to_login(&after), "the old session ended");

    // Ended by its maker: the link says so.
    let revoked = web_pages::send(
        &f,
        "POST",
        &format!("/web/syncplay/links/{code}/revoke"),
        Some(&in_group),
        None,
    )
    .await;
    assert_eq!(web_pages::location(&revoked), "/web/syncplay");
    let ended = web_pages::send(&f, "GET", &format!("/web/guest/{code}"), None, None).await;
    let ended = web_pages::text(ended).await;
    assert!(ended.contains("This link has ended."), "{ended}");
}
