//! Playlists and collections in item lists: who sees them, and their
//! items under `/Items?parentId=`.

use crate::common;

use axum::http::StatusCode;
use chrono::TimeZone;
use chrono::Utc;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::PathCase;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use common::Fixture;

fn id(item: &Item) -> String {
    item.id.as_uuid().simple().to_string()
}

async fn playlist(f: &Fixture, ids: &[&Item]) -> String {
    let ids: Vec<String> = ids.iter().map(|item| id(item)).collect();
    let (status, text) = common::post(
        f,
        "admin-token",
        "/Playlists",
        &json!({"Name": "Mix", "Ids": ids}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let result: Value = serde_json::from_str(&text).expect("JSON");
    result["Id"].as_str().expect("an id").to_owned()
}

/// A collection of `ids` made by the administrator (granted the
/// permission here).
async fn collection(f: &Fixture, ids: &[&Item]) -> String {
    collection_named(f, "Set", ids).await
}

async fn collection_named(f: &Fixture, name: &str, ids: &[&Item]) -> String {
    sqlx::query("UPDATE users SET enable_collection_management = true WHERE id = $1")
        .bind(f.users[0])
        .execute(f.database.pool())
        .await
        .expect("grants");
    let ids: Vec<String> = ids.iter().map(|item| id(item)).collect();
    let uri = format!("/Collections?name={name}&ids={}", ids.join(","));
    let (status, text) = common::send(f, axum::http::Method::POST, "admin-token", &uri, None).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let result: Value = serde_json::from_str(&text).expect("JSON");
    result["Id"].as_str().expect("an id").to_owned()
}

#[foxden_test_database::test]
async fn playlists_show_to_whom_they_are_shared(pool: PgPool) {
    let f = common::fixture(pool).await;
    let mix = playlist(&f, &[&f.heat, &f.bluey]).await;
    let erin = f.users[1].simple();
    let item_uri = format!("/Users/{erin}/Items/{mix}");
    assert_eq!(
        common::get(&f, "erin-token", &item_uri).await.0,
        StatusCode::NOT_FOUND,
        "private"
    );
    let share = format!("/Playlists/{mix}/Users/{erin}");
    common::post(&f, "admin-token", &share, &json!({})).await;
    let (status, body) = common::get(&f, "erin-token", &item_uri).await;
    assert_eq!(status, StatusCode::OK, "shared: {body}");
    let items = common::list(
        &f,
        "erin-token",
        &format!("/Items?userId={erin}&parentId={mix}"),
    )
    .await;
    assert_eq!(common::names(&items), ["Bluey"], "only what erin may see");
}

#[foxden_test_database::test]
async fn playlist_items_in_order(pool: PgPool) {
    let f = common::fixture(pool).await;
    let mix = playlist(&f, &[&f.heat, &f.alien]).await;
    let admin = f.users[0].simple();
    let base = format!("/Items?userId={admin}&parentId={mix}");
    let items = common::list(&f, "admin-token", &base).await;
    assert_eq!(common::names(&items), ["Heat", "Alien"], "playlist order");
    let page = common::list(&f, "admin-token", &format!("{base}&startIndex=1&limit=1")).await;
    assert_eq!(
        (common::names(&page), &page["TotalRecordCount"]),
        (vec!["Alien"], &json!(2))
    );
    let sorted = common::list(&f, "admin-token", &format!("{base}&sortBy=SortName")).await;
    assert_eq!(
        common::names(&sorted),
        ["Alien", "Heat"],
        "a requested sort wins"
    );
}

/// The metadata editor's display order is kept and orders the items.
#[foxden_test_database::test]
async fn collections_by_their_display_order(pool: PgPool) {
    let f = common::fixture(pool).await;
    // Premiere, name and added order all differ.
    for (movie, year) in [(&f.heat, 1970), (&f.bluey, 1975), (&f.alien, 1979)] {
        let mut dated = movie.clone();
        dated.dates.premiere_date = Utc.with_ymd_and_hms(year, 1, 1, 0, 0, 0).single();
        f.database.items().save(&dated).await.expect("saves");
    }
    let set = collection(&f, &[&f.bluey, &f.alien, &f.heat]).await;
    let admin = f.users[0].simple();
    let list = format!("/Items?userId={admin}&parentId={set}");
    let item_uri = format!("/Items/{set}");
    let mut dto = json_ok(&f, "admin-token", &item_uri).await;
    assert_eq!(dto["DisplayOrder"], "PremiereDate", "Jellyfin's default");
    let items = common::list(&f, "admin-token", &list).await;
    assert_eq!(common::names(&items), ["Heat", "Bluey", "Alien"]);
    for (order, names) in [
        ("SortName", ["Alien", "Bluey", "Heat"]),
        ("Default", ["Bluey", "Alien", "Heat"]),
    ] {
        dto["DisplayOrder"] = json!(order);
        let (status, text) = common::post(&f, "admin-token", &item_uri, &dto).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{text}");
        let shown = json_ok(&f, "admin-token", &item_uri).await;
        assert_eq!(shown["DisplayOrder"], order, "kept");
        let items = common::list(&f, "admin-token", &list).await;
        assert_eq!(common::names(&items), names, "{order}");
    }
    let sorted = common::list(&f, "admin-token", &format!("{list}&sortBy=SortName")).await;
    assert_eq!(
        common::names(&sorted),
        ["Alien", "Bluey", "Heat"],
        "a requested sort wins"
    );
}

#[foxden_test_database::test]
async fn collections_by_premiere_date_and_visibility(pool: PgPool) {
    let f = common::fixture(pool).await;
    // Premiere order differs from name order.
    for (movie, year) in [(&f.heat, 1970), (&f.alien, 1979)] {
        let mut dated = movie.clone();
        dated.dates.premiere_date = Utc.with_ymd_and_hms(year, 1, 1, 0, 0, 0).single();
        f.database.items().save(&dated).await.expect("saves");
    }
    let set = collection(&f, &[&f.heat, &f.alien]).await;
    let admin = f.users[0].simple();
    let items = common::list(
        &f,
        "admin-token",
        &format!("/Items?userId={admin}&parentId={set}"),
    )
    .await;
    assert_eq!(common::names(&items), ["Heat", "Alien"], "by premiere date");
    let libraries = f.database.libraries().all().await.expect("reads");
    let collections = libraries
        .iter()
        .find(|library| library.name == "Collections")
        .expect("made");
    let folders = vec![f.kids.id.to_string(), collections.id.to_string()];
    sqlx::query(
        "UPDATE user_preferences SET values = $2 WHERE user_id = $1 AND kind = 'EnabledFolders'",
    )
    .bind(f.users[1])
    .bind(folders)
    .execute(f.database.pool())
    .await
    .expect("enables");
    let erin = f.users[1].simple();
    let item_uri = format!("/Users/{erin}/Items/{set}");
    assert_eq!(
        common::get(&f, "erin-token", &item_uri).await.0,
        StatusCode::NOT_FOUND,
        "only movies erin can't see"
    );
    let add = format!("/Collections/{set}/Items?ids={}", id(&f.bluey));
    common::send(&f, axum::http::Method::POST, "admin-token", &add, None).await;
    assert_eq!(
        common::get(&f, "erin-token", &item_uri).await.0,
        StatusCode::OK,
        "Bluey is in Kids"
    );
    let items = common::list(
        &f,
        "erin-token",
        &format!("/Items?userId={erin}&parentId={set}"),
    )
    .await;
    assert_eq!(common::names(&items), ["Bluey"]);
    let person = common::item(ItemKind::Person, "/data/People/A/Al", "Al", None);
    f.database.items().save(&person).await.expect("saves");
    let people = collection_named(&f, "People", &[&person]).await;
    let uri = format!("/Users/{erin}/Items/{people}");
    assert_eq!(
        common::get(&f, "erin-token", &uri).await.0,
        StatusCode::OK,
        "no items in libraries"
    );
}

async fn json_ok(f: &Fixture, token: &str, uri: &str) -> Value {
    let (status, body) = common::get(f, token, uri).await;
    assert_eq!(status, StatusCode::OK, "{uri}: {body}");
    serde_json::from_str(&body).expect("JSON")
}

#[foxden_test_database::test]
async fn the_playlists_view(pool: PgPool) {
    let f = common::fixture(pool).await;
    let admin = f.users[0].simple();
    let erin = f.users[1].simple();
    let views = json_ok(&f, "admin-token", &format!("/UserViews?userId={admin}")).await;
    assert!(
        !common::names(&views).contains(&"Playlists"),
        "no playlists yet"
    );
    let mix = playlist(&f, &[&f.heat]).await;
    let views = json_ok(&f, "admin-token", &format!("/UserViews?userId={admin}")).await;
    let view = views["Items"]
        .as_array()
        .expect("views")
        .iter()
        .find(|view| view["Name"] == "Playlists")
        .expect("the playlists view")
        .clone();
    assert_eq!(
        (&view["Type"], &view["CollectionType"]),
        (&json!("UserView"), &json!("playlists")),
        "a view of the user's own over the playlists folder"
    );
    let folder_id: Uuid = sqlx::query_scalar("SELECT id FROM items WHERE kind = 'PlaylistsFolder'")
        .fetch_one(f.database.pool())
        .await
        .expect("the folder");
    let key = format!(
        "38_namedview_Playlists{admin}{}playlists",
        folder_id.simple()
    );
    let expected =
        ItemId::from_key(ItemKind::UserView, &key, "", PathCase::Sensitive).expect("an id");
    assert_eq!(
        view["Id"],
        json!(expected.as_uuid().simple().to_string()),
        "GetNamedView's id"
    );
    let uri = format!("/Users/{admin}/Items/{}", expected.as_uuid().simple());
    let item = json_ok(&f, "admin-token", &uri).await;
    assert_eq!(
        (&item["Type"], &item["Name"]),
        (&json!("UserView"), &json!("Playlists"))
    );
    let view_id = expected.as_uuid().simple();
    let uri = format!("/Items/Filters?userId={admin}&parentId={view_id}");
    assert_eq!(common::get(&f, "admin-token", &uri).await.0, StatusCode::OK);
    let uri = format!("/UserFavoriteItems/{view_id}?userId={admin}");
    let (status, _) = common::post(&f, "admin-token", &uri, &json!({})).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "the view takes no user data");
    let erin_views = json_ok(&f, "erin-token", &format!("/UserViews?userId={erin}")).await;
    assert!(
        !common::names(&erin_views).contains(&"Playlists"),
        "erin sees no playlist"
    );
    let folder = view["Id"].as_str().expect("an id");
    let listed = common::list(
        &f,
        "admin-token",
        &format!("/Items?userId={admin}&parentId={folder}"),
    )
    .await;
    assert_eq!(common::names(&listed), ["Mix"]);
    assert_eq!(listed["Items"][0]["Id"], json!(mix));
    assert_eq!(listed["Items"][0]["ChildCount"], 1, "without the field");
    let without_user_data = common::list(
        &f,
        "admin-token",
        &format!("/Items?userId={admin}&parentId={folder}&enableUserData=false"),
    )
    .await;
    assert_eq!(
        without_user_data["Items"][0]["ChildCount"], 1,
        "nor user data"
    );
}

#[foxden_test_database::test]
async fn counts_and_played_state(pool: PgPool) {
    let f = common::fixture(pool).await;
    let ids = vec![id(&f.heat), id(&f.alien)];
    let body = json!({"Name": "Films", "Ids": ids, "MediaType": "Video"});
    let (status, text) = common::post(&f, "admin-token", "/Playlists", &body).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let films: Value = serde_json::from_str(&text).expect("JSON");
    let films = films["Id"].as_str().expect("an id").to_owned();
    let admin = f.users[0].simple();
    let uri = format!("/Users/{admin}/Items/{films}");
    let dto = json_ok(&f, "admin-token", &uri).await;
    assert_eq!(dto["ChildCount"], 2, "{dto}");
    assert_eq!(
        (
            &dto["UserData"]["UnplayedItemCount"],
            &dto["UserData"]["Played"]
        ),
        (&json!(2), &json!(false))
    );
    let heat = format!("/UserPlayedItems/{}", id(&f.heat));
    common::send(&f, axum::http::Method::POST, "admin-token", &heat, None).await;
    assert_eq!(
        json_ok(&f, "admin-token", &uri).await["UserData"]["UnplayedItemCount"],
        1
    );
    let (status, body) = common::send(
        &f,
        axum::http::Method::POST,
        "admin-token",
        &format!("/UserPlayedItems/{films}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let marked: Value = serde_json::from_str(&body).expect("JSON");
    assert_eq!(
        (&marked["Played"], &marked["UnplayedItemCount"]),
        (&json!(true), &json!(0)),
        "its items marked"
    );
    let set = collection(&f, &[&f.heat, &f.alien, &f.bluey]).await;
    let set_uri = format!("/Users/{admin}/Items/{set}?fields=ChildCount");
    let dto = json_ok(&f, "admin-token", &set_uri).await;
    assert_eq!(dto["ChildCount"], 3);
    assert_eq!(dto["UserData"]["UnplayedItemCount"], 1, "Bluey");
}

#[foxden_test_database::test]
async fn collapsing_movies_into_collections(pool: PgPool) {
    let f = common::fixture(pool).await;
    let set = collection(&f, &[&f.alien]).await;
    let admin = f.users[0].simple();
    let movies = format!(
        "/Items?userId={admin}&recursive=true&includeItemTypes=Movie,BoxSet&parentId={}",
        id(&f.movies)
    );
    let asked = format!("{movies}&collapseBoxSetItems=true&sortBy=SortName");
    let ungrouped = common::list(&f, "admin-token", &asked).await;
    assert!(
        common::names(&ungrouped).contains(&"Alien"),
        "the server groups nothing: {ungrouped}"
    );
    let mut server = (*f.config.server()).clone();
    server.enable_grouping_movies_into_collections = true;
    f.config.save_server(server).expect("saves");
    let collapsed = common::list(&f, "admin-token", &asked).await;
    assert_eq!(
        common::names(&collapsed),
        ["Heat", "Set"],
        "Alien behind its collection, sorted after"
    );
    assert_eq!(collapsed["TotalRecordCount"], 2);
    assert_eq!(collapsed["Items"][1]["Id"], json!(set));
    let paged = common::list(&f, "admin-token", &format!("{asked}&startIndex=1")).await;
    assert_eq!(common::names(&paged), ["Set"], "paged after collapsing");
    let by_default = common::list(&f, "admin-token", &format!("{movies}&sortBy=SortName")).await;
    assert_eq!(
        common::names(&by_default),
        ["Heat", "Set"],
        "grouped by the server"
    );
    let refused = common::list(&f, "admin-token", &format!("{asked}&isFavorite=false")).await;
    assert!(
        common::names(&refused).contains(&"Alien"),
        "filters refuse collapsing"
    );
    let declined = common::list(
        &f,
        "admin-token",
        &format!("{movies}&collapseBoxSetItems=false"),
    )
    .await;
    assert!(common::names(&declined).contains(&"Alien"), "declined");
    let key = common::list(
        &f,
        "key-token",
        &asked.replace(&format!("userId={admin}&"), ""),
    )
    .await;
    assert!(
        common::names(&key).contains(&"Alien"),
        "no user, no collapsing"
    );
}
