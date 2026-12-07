//! `UserViewsController` through the API router: the user's libraries
//! as views and the grouping options.

use crate::common;

use axum::http::StatusCode;
use jf_core::LibraryType;
use jf_model::generated::objects::BaseItemDtoQueryResult;
use jf_model::generated::objects::SpecialViewOptionDto;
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

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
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

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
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
