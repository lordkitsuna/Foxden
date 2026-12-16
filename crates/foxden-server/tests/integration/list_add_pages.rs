//! The web client's "Add to playlist" and "Add to collection" pages
//! (`/web/add/playlist`, `/web/add/collection`, P23.5e1).

use axum::http::StatusCode;
use axum::response::Response;
use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

use crate::metadata_editor_pages;
use crate::web_pages;
use crate::web_pages::Fixture;

/// The ids of the children of `parent` the user sees.
async fn children(f: &Fixture, cookie: &str, parent: &str) -> Vec<String> {
    let found = web_pages::api_json(f, cookie, &format!("/Items?ParentId={parent}")).await;
    found["Items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item["Id"].as_str().map(str::to_owned))
        .collect()
}

/// The item id at the end of a redirect to `/web/item/{id}`.
fn opened(location: &str) -> String {
    location
        .strip_prefix("/web/item/")
        .expect("an item page")
        .to_owned()
}

/// Posts the "Add to playlist" form.
async fn add_to_playlist(f: &Fixture, cookie: &str, form: String) -> Response {
    web_pages::send(f, "POST", "/web/add/playlist", Some(cookie), Some(&form)).await
}

/// The id of the item named `name`.
async fn id_of(pool: &PgPool, name: &str) -> String {
    let id: Uuid = sqlx::query_scalar("SELECT id FROM items WHERE name = $1")
        .bind(name)
        .fetch_one(pool)
        .await
        .expect("item");
    id.simple().to_string()
}

#[foxden_test_database::test]
async fn items_go_into_new_and_existing_playlists(pool: PgPool) {
    let f = web_pages::fixture(pool.clone()).await;
    let cookie = metadata_editor_pages::signed_in(&f, &pool, false).await;
    web_pages::save_album(&f).await;
    let first = id_of(&pool, "Polaris").await;
    let second = id_of(&pool, "Small Hours").await;
    let page = web_pages::page_text(&f, &cookie, &format!("/web/add/playlist?id={first}")).await;
    assert!(
        page.contains(&format!("name=\"id\" value=\"{first}\"")),
        "{page}"
    );

    let unnamed = add_to_playlist(&f, &cookie, format!("id={first}&playlist=&name=")).await;
    assert_eq!(
        web_pages::location(&unnamed),
        format!("/web/add/playlist?id={first}&failed=1")
    );

    let created = add_to_playlist(
        &f,
        &cookie,
        format!("id={first}&playlist=&name=Night+drive"),
    )
    .await;
    let playlist = opened(web_pages::location(&created));
    let page = web_pages::page_text(&f, &cookie, &format!("/web/add/playlist?id={second}")).await;
    assert!(
        page.contains(&format!("value=\"{playlist}\">Night drive</option>")),
        "{page}"
    );
    let added = add_to_playlist(
        &f,
        &cookie,
        format!("id={second}&playlist={playlist}&name="),
    )
    .await;
    assert_eq!(opened(web_pages::location(&added)), playlist);
    let entries: Value =
        web_pages::api_json(&f, &cookie, &format!("/Playlists/{playlist}/Items")).await;
    let ids: Vec<&str> = entries["Items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| entry["Id"].as_str())
        .collect();
    assert_eq!(ids, [first.as_str(), second.as_str()], "{entries}");
}

#[foxden_test_database::test]
async fn collection_managers_make_and_fill_collections(pool: PgPool) {
    let f = web_pages::fixture(pool.clone()).await;
    let cookie = metadata_editor_pages::signed_in(&f, &pool, false).await;
    let heat = f.heat.as_uuid().simple().to_string();
    let uri = format!("/web/add/collection?id={heat}");
    let refused = web_pages::send(&f, "GET", &uri, Some(&cookie), None).await;
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);

    sqlx::query("UPDATE users SET enable_collection_management = true WHERE username = 'erin'")
        .execute(&pool)
        .await
        .expect("permission");
    let page = web_pages::page_text(&f, &cookie, &uri).await;
    assert!(page.contains("name=\"collection\""), "{page}");
    let created = web_pages::send(
        &f,
        "POST",
        "/web/add/collection",
        Some(&cookie),
        Some(&format!(
            "id={heat}&collection=&name=Michael+Mann+Collection"
        )),
    )
    .await;
    let collection = opened(web_pages::location(&created));
    assert_eq!(children(&f, &cookie, &collection).await, [heat]);
    let page = web_pages::page_text(&f, &cookie, &uri).await;
    assert!(page.contains("Michael Mann Collection</option>"), "{page}");
}

/// The names of the playlist's entries in order, and their entry ids.
async fn entries(f: &Fixture, cookie: &str, playlist: &str) -> Vec<(String, String)> {
    let found = web_pages::api_json(f, cookie, &format!("/Playlists/{playlist}/Items")).await;
    found["Items"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|entry| {
            let part = |key: &str| entry[key].as_str().unwrap_or_default().to_owned();
            (part("Name"), part("PlaylistItemId"))
        })
        .collect()
}

#[foxden_test_database::test]
async fn playlist_entries_are_moved_and_removed(pool: PgPool) {
    let f = web_pages::fixture(pool.clone()).await;
    let cookie = metadata_editor_pages::signed_in(&f, &pool, false).await;
    web_pages::save_album(&f).await;
    let first = id_of(&pool, "Polaris").await;
    let second = id_of(&pool, "Small Hours").await;
    let created = add_to_playlist(
        &f,
        &cookie,
        format!("id={first}&id={second}&playlist=&name=Mix"),
    )
    .await;
    let playlist = opened(web_pages::location(&created));
    let page = web_pages::page_text(&f, &cookie, &format!("/web/item/{playlist}")).await;
    let polaris = page.find(">Polaris</a>").expect("the first entry");
    let small_hours = page.find(">Small Hours</a>").expect("the second entry");
    assert!(polaris < small_hours, "in order");
    assert!(
        page.contains(&format!("web/list/{playlist}/move")),
        "{page}"
    );

    let listed = entries(&f, &cookie, &playlist).await;
    let moved = web_pages::send(
        &f,
        "POST",
        &format!("/web/list/{playlist}/move"),
        Some(&cookie),
        Some(&format!("entry={}&to=1", listed[0].1)),
    )
    .await;
    assert_eq!(web_pages::location(&moved), format!("/web/item/{playlist}"));
    let names: Vec<String> = entries(&f, &cookie, &playlist)
        .await
        .into_iter()
        .map(|entry| entry.0)
        .collect();
    assert_eq!(names, ["Small Hours", "Polaris"]);

    let listed = entries(&f, &cookie, &playlist).await;
    web_pages::send(
        &f,
        "POST",
        &format!("/web/list/{playlist}/remove"),
        Some(&cookie),
        Some(&format!("kind=playlist&entry={}", listed[0].1)),
    )
    .await;
    let names: Vec<String> = entries(&f, &cookie, &playlist)
        .await
        .into_iter()
        .map(|entry| entry.0)
        .collect();
    assert_eq!(names, ["Polaris"]);
}

#[foxden_test_database::test]
async fn collection_managers_remove_items(pool: PgPool) {
    let f = web_pages::fixture(pool.clone()).await;
    let cookie = metadata_editor_pages::signed_in(&f, &pool, true).await;
    sqlx::query("UPDATE users SET enable_collection_management = true WHERE username = 'erin'")
        .execute(&pool)
        .await
        .expect("permission");
    let heat = f.heat.as_uuid().simple().to_string();
    let created = web_pages::send(
        &f,
        "POST",
        "/web/add/collection",
        Some(&cookie),
        Some(&format!("id={heat}&collection=&name=Mann")),
    )
    .await;
    let collection = opened(web_pages::location(&created));
    let page = web_pages::page_text(&f, &cookie, &format!("/web/item/{collection}")).await;
    assert!(page.contains("Remove from collection"), "{page}");
    let removed = web_pages::send(
        &f,
        "POST",
        &format!("/web/list/{collection}/remove"),
        Some(&cookie),
        Some(&format!("kind=collection&entry={heat}")),
    )
    .await;
    assert_eq!(
        web_pages::location(&removed),
        format!("/web/item/{collection}")
    );
    assert!(children(&f, &cookie, &collection).await.is_empty());
}
