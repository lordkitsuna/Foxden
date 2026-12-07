//! `/rs/Library/Unmatched` (our extension).

use crate::common;

use std::sync::Arc;

use axum::http::StatusCode;
use jf_api::AppState;
use jf_api::ConfigStore;
use jf_api::ServerEnvironment;
use jf_core::ServerIdentity;
use serde_json::Value;
use sqlx::PgPool;

use common::Fixture;

async fn report(f: &Fixture, query: &str) -> Value {
    let (status, body) =
        common::get(f, "admin-token", &format!("/rs/Library/Unmatched{query}")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    serde_json::from_str(&body).expect("JSON")
}

fn names(page: &Value) -> Vec<&str> {
    page["Items"]
        .as_array()
        .expect("list")
        .iter()
        .map(|item| item["Name"].as_str().expect("name"))
        .collect()
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn movies_and_series_without_provider_ids(pool: PgPool) {
    let f = common::fixture(pool).await;
    let (series, _) = common::add_show(&f).await;
    let mut alien = f.alien.clone();
    alien.provider_ids.set("Tmdb", "348");
    f.database.items().save(&alien).await.expect("saves");
    let page = report(&f, "").await;
    assert_eq!(
        names(&page),
        ["Bluey", "Bluey Show", "Heat"],
        "Alien is identified; episodes are not listed"
    );
    assert_eq!(page["TotalRecordCount"], 3);
    let show = &page["Items"][1];
    assert_eq!(show["Type"], "Series");
    assert_eq!(show["Id"], series.id.as_uuid().simple().to_string());
    assert_eq!(show["LibraryId"], f.kids.id.as_uuid().simple().to_string());
    let movies = report(&f, &format!("?parentId={}", f.movies.id)).await;
    assert_eq!(names(&movies), ["Heat"]);
    let second = report(&f, "?startIndex=1&limit=1").await;
    assert_eq!(names(&second), ["Bluey Show"]);
    assert_eq!(second["TotalRecordCount"], 3);
    assert_eq!(second["StartIndex"], 1);
    for query in [
        "?limit=0",
        "?limit=1001",
        "?startIndex=-1",
        "?parentId=nope",
    ] {
        let uri = format!("/rs/Library/Unmatched{query}");
        assert_eq!(
            common::get(&f, "admin-token", &uri).await.0,
            StatusCode::BAD_REQUEST,
            "{query}"
        );
    }
    assert_eq!(
        common::get(&f, "erin-token", "/rs/Library/Unmatched")
            .await
            .0,
        StatusCode::FORBIDDEN
    );
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn switched_off(pool: PgPool) {
    let mut f = common::fixture(pool).await;
    let dirs = tempfile::tempdir().expect("config");
    std::fs::write(
        dirs.path().join("extensions.toml"),
        "UnmatchedReport = false\n",
    )
    .expect("written");
    let config = Arc::new(ConfigStore::open(dirs.path()).expect("config"));
    let mut server = (*config.server()).clone();
    server.is_startup_wizard_completed = true;
    config.save_server(server).expect("saved");
    let state = AppState::new(
        config,
        f.database.clone(),
        Arc::new(ServerIdentity::with_id(common::SERVER_ID.to_owned())),
        Arc::new(ServerEnvironment::for_dir(dirs.path())),
    );
    f.app = jf_api::api_router(state);
    assert_eq!(
        common::get(&f, "admin-token", "/rs/Library/Unmatched")
            .await
            .0,
        StatusCode::NOT_FOUND
    );
}
