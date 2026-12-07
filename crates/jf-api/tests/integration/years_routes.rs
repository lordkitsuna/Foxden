//! `/Years` and `/Years/{year}` through the API router.

use crate::common;

use std::path::Path;

use axum::http::StatusCode;
use jf_core::PathCase;
use serde_json::Value;
use sqlx::PgPool;

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn years_of_the_items_seen(pool: PgPool) {
    let f = common::fixture(pool).await;
    let years = common::list(&f, "admin-token", "/Years").await;
    assert_eq!(common::names(&years), ["1979", "1995"], "Bluey has no year");
    assert_eq!(years["Items"][0]["Type"], "Year");
    assert_eq!(years["TotalRecordCount"], 2);
    let descending = common::list(&f, "admin-token", "/Years?sortOrder=Descending").await;
    assert_eq!(common::names(&descending), ["1995", "1979"]);
    let paged = common::list(&f, "admin-token", "/Years?startIndex=1&limit=1").await;
    assert_eq!(common::names(&paged), ["1995"]);
    assert_eq!(paged["TotalRecordCount"], 2, "years, not items");
    assert!(
        common::names(&common::list(&f, "erin-token", "/Years").await).is_empty(),
        "Kids only"
    );
    let children = format!("/Years?parentId={}&recursive=false", f.movies.id);
    assert_eq!(
        common::names(&common::list(&f, "admin-token", &children).await),
        ["1979", "1995"]
    );
    let one = format!("/Years?parentId={}", f.heat.id);
    assert_eq!(
        common::names(&common::list(&f, "admin-token", &one).await),
        ["1995"],
        "one item"
    );
    let series = common::list(&f, "admin-token", "/Years?includeItemTypes=Series").await;
    assert!(common::names(&series).is_empty(), "no series");
    let key = common::list(&f, "key-token", "/Years").await;
    assert_eq!(
        common::names(&key),
        ["1979", "1995"],
        "the root for an API key"
    );
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn one_year(pool: PgPool) {
    let f = common::fixture(pool).await;
    let (status, body) = common::get(&f, "admin-token", "/Years/1995").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let year: Value = serde_json::from_str(&body).expect("JSON");
    assert_eq!(year["Name"], "1995");
    assert_eq!(year["Type"], "Year");
    let id = jf_core::year_id(1995, Path::new("/data"), PathCase::Insensitive);
    assert_eq!(year["Id"], id.as_uuid().simple().to_string());
    let (status, _) = common::get(&f, "admin-token", "/Years/0").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "years start at 1");
    let (status, _) = common::get(&f, "admin-token", "/Years/soon").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "not a number");
}
