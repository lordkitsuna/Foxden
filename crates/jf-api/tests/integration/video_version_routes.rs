//! The version endpoints of `VideosController` (ADR 0017: no versions).

use crate::common;

use axum::http::Method;
use axum::http::StatusCode;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn additional_parts_are_always_empty(pool: PgPool) {
    let f = common::fixture(pool).await;
    let empty = json!({"Items": [], "TotalRecordCount": 0, "StartIndex": 0});
    let heat = format!("/Videos/{}/AdditionalParts", f.heat.id);
    for (token, uri) in [
        ("admin-token", heat.clone()),
        ("key-token", heat.clone()),
        (
            "admin-token",
            format!("/Videos/{}/AdditionalParts", f.movies.id),
        ),
        (
            "admin-token",
            format!("/Videos/{}/AdditionalParts", uuid::Uuid::nil()),
        ),
    ] {
        let (status, body) = common::get(&f, token, &uri).await;
        assert_eq!(status, StatusCode::OK, "{uri}: {body}");
        assert_eq!(
            serde_json::from_str::<Value>(&body).expect("JSON"),
            empty,
            "{uri}"
        );
    }
    let (status, body) = common::get(&f, "erin-token", &heat).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "not in her libraries");
    assert!(
        body.contains("\"title\":\"Not Found\""),
        "ProblemDetails: {body}"
    );
    let unknown = format!("/Videos/{}/AdditionalParts", uuid::Uuid::new_v4());
    assert_eq!(
        common::get(&f, "admin-token", &unknown).await.0,
        StatusCode::NOT_FOUND
    );
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn alternate_sources_have_nothing_to_delete(pool: PgPool) {
    let f = common::fixture(pool).await;
    let delete = |token: &'static str, id: String| {
        let f = &f;
        async move {
            let uri = format!("/Videos/{id}/AlternateSources");
            common::send(f, Method::DELETE, token, &uri, None).await.0
        }
    };
    assert_eq!(
        delete("admin-token", f.heat.id.to_string()).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        delete("key-token", f.heat.id.to_string()).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        delete("admin-token", f.movies.id.to_string()).await,
        StatusCode::NOT_FOUND,
        "not a video"
    );
    let unknown = uuid::Uuid::new_v4().to_string();
    assert_eq!(delete("admin-token", unknown).await, StatusCode::NOT_FOUND);
    assert_eq!(
        delete("erin-token", f.bluey.id.to_string()).await,
        StatusCode::FORBIDDEN
    );
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn merging_is_refused(pool: PgPool) {
    let f = common::fixture(pool).await;
    let uri = format!("/Videos/MergeVersions?ids={},{}", f.heat.id, f.alien.id);
    let (status, body) = common::send(&f, Method::POST, "admin-token", &uri, None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.contains("Merging versions is not supported"), "{body}");
    let (status, body) = common::send(
        &f,
        Method::POST,
        "admin-token",
        "/Videos/MergeVersions",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.contains("The ids field is required."), "{body}");
    let (status, _) = common::send(&f, Method::POST, "erin-token", &uri, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}
