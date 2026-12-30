//! `UserViewsController` through the API router: the user's libraries
//! as views and the grouping options.

use crate::common;

use axum::http::StatusCode;
use foxden_core::LibraryType;
use foxden_model::generated::objects::BaseItemDtoQueryResult;
use foxden_model::generated::objects::SpecialViewOptionDto;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use common::Fixture;

async fn views(f: &Fixture, token: &str, uri: &str) -> Value {
    let (status, body) = common::get(f, token, uri).await;
    assert_eq!(status, StatusCode::OK, "{uri}: {body}");
    serde_json::from_str::<BaseItemDtoQueryResult>(&body).expect("a BaseItemDtoQueryResult");
    serde_json::from_str(&body).expect("JSON")
}

async fn set_preference(f: &Fixture, user: Uuid, kind: &str, values: Vec<String>) {
    sqlx::query(
        "INSERT INTO user_preferences (user_id, kind, values) VALUES ($1, $2, $3)
         ON CONFLICT (user_id, kind) DO UPDATE SET values = EXCLUDED.values",
    )
    .bind(user)
    .bind(kind)
    .bind(values)
    .execute(f.database.pool())
    .await
    .expect("preference");
}

#[foxden_test_database::test]
async fn libraries_in_the_users_order(pool: PgPool) {
    let f = common::fixture(pool).await;
    let [admin, erin] = f.users;
    let all = views(&f, "admin-token", "/UserViews").await;
    assert_eq!(common::names(&all), ["Kids", "Movies"], "by sort name");
    assert_eq!(all["TotalRecordCount"], 2);
    assert_eq!(all["StartIndex"], 0);
    let movies = &all["Items"][1];
    assert_eq!(movies["CollectionType"], "movies");
    assert_eq!(
        movies["DisplayPreferencesId"],
        f.movies.id.to_string().replace('-', "")
    );
    assert!(movies["UserData"].is_object(), "every field");
    assert_eq!(
        common::names(&views(&f, "erin-token", "/UserViews").await),
        ["Kids"]
    );
    let legacy = format!("/Users/{erin}/Views");
    assert_eq!(
        common::names(&views(&f, "admin-token", &legacy).await),
        ["Kids"]
    );
    set_preference(&f, admin, "OrderedViews", vec![f.movies.id.to_string()]).await;
    assert_eq!(
        common::names(&views(&f, "admin-token", "/UserViews").await),
        ["Movies", "Kids"],
        "the user's order first"
    );
    set_preference(&f, admin, "MyMediaExcludes", vec![f.kids.id.to_string()]).await;
    assert_eq!(
        common::names(&views(&f, "admin-token", "/UserViews").await),
        ["Movies"],
        "hidden from My Media"
    );
    assert_eq!(
        common::names(&views(&f, "admin-token", "/UserViews?includeHidden=true").await),
        ["Movies", "Kids"]
    );
    let (status, body) = common::get(&f, "key-token", "/UserViews").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "no user");
    assert_eq!(body, "Error processing request.", "the exception path");
}

#[foxden_test_database::test]
async fn grouping_options_list_movie_tv_and_mixed_libraries(pool: PgPool) {
    let f = common::fixture(pool).await;
    common::add_library(&f, "Music", LibraryType::Music).await;
    let (status, body) = common::get(&f, "admin-token", "/UserViews/GroupingOptions").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    serde_json::from_str::<Vec<SpecialViewOptionDto>>(&body).expect("options");
    let options: Value = serde_json::from_str(&body).expect("JSON");
    assert_eq!(
        options,
        json!([
            {"Name": "Kids", "Id": f.kids.id.to_string().replace('-', "")},
            {"Name": "Movies", "Id": f.movies.id.to_string().replace('-', "")}
        ])
    );
    let erin = f.users[1];
    let (status, body) =
        common::get(&f, "erin-token", &format!("/Users/{erin}/GroupingOptions")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let options: Value = serde_json::from_str(&body).expect("JSON");
    assert_eq!(options.as_array().expect("a list").len(), 1, "her library");
    let (status, _) = common::get(&f, "key-token", "/UserViews/GroupingOptions").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "no user");
}

fn set_folder_view(f: &Fixture, enabled: bool) {
    let mut server = (*f.config.server()).clone();
    server.enable_folder_view = enabled;
    f.config.save_server(server).expect("saves");
}

#[foxden_test_database::test]
async fn the_folders_view_lists_the_users_libraries(pool: PgPool) {
    let f = common::fixture(pool).await;
    let [admin, erin] = f.users;
    set_folder_view(&f, true);
    let all = views(&f, "admin-token", "/UserViews").await;
    assert_eq!(common::names(&all), ["Folders", "Kids", "Movies"]);
    let view = &all["Items"][0];
    assert_eq!(
        (&view["Type"], &view["CollectionType"]),
        (&json!("UserView"), &json!("folders"))
    );
    assert_eq!(view["ChildCount"], 2, "the libraries, not the playlists");
    let erin_views = views(&f, "erin-token", "/UserViews").await;
    let erin_folders = &erin_views["Items"][0];
    assert_eq!(erin_folders["Name"], "Folders");
    assert_eq!(erin_folders["ChildCount"], 1, "the libraries she may see");
    let id = view["Id"].as_str().expect("an id").to_owned();
    let item = format!("/Users/{admin}/Items/{id}");
    let (status, body) = common::get(&f, "admin-token", &item).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("\"Name\":\"Folders\""), "{body}");
    let children = |user: Uuid| format!("/Items?userId={user}&parentId={id}");
    assert_eq!(
        common::names(&views(&f, "admin-token", &children(admin)).await),
        ["Kids", "Movies"]
    );
    assert_eq!(
        common::names(&views(&f, "erin-token", &children(erin)).await),
        ["Kids"],
        "only the libraries the user may see"
    );
    set_folder_view(&f, false);
    assert_eq!(
        common::names(&views(&f, "admin-token", "/UserViews").await),
        ["Kids", "Movies"]
    );
    assert_eq!(
        common::get(&f, "admin-token", &item).await.0,
        StatusCode::NOT_FOUND,
        "gone when switched off"
    );
}
