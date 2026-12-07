//! `POST /Items/{itemId}/Refresh`.

use crate::common;

use axum::http::Method;
use axum::http::StatusCode;
use jf_core::MetadataRefreshMode;
use jf_core::RefreshOptions;
use jf_library::build::RefreshScope;
use sqlx::PgPool;

use common::Fixture;

async fn refresh(f: &Fixture, token: &str, uri: &str) -> StatusCode {
    common::send(f, Method::POST, token, uri, None).await.0
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn a_refresh_is_queued_with_its_options(pool: PgPool) {
    let f = common::fixture(pool).await;
    let heat = f.heat.id.as_uuid().simple();
    let uri = format!(
        "/Items/{heat}/Refresh?metadataRefreshMode=fullrefresh&imageRefreshMode=Default\
         &replaceAllMetadata=TRUE&regenerateTrickplay=true"
    );
    assert_eq!(
        refresh(&f, "admin-token", &uri).await,
        StatusCode::NO_CONTENT
    );
    let movies = f.movies.id.as_uuid();
    let plain = format!("/Items/{movies}/Refresh");
    assert_eq!(
        refresh(&f, "admin-token", &plain).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        f.scans.queued_refreshes(),
        [
            RefreshScope {
                root: f.heat.id,
                options: RefreshOptions {
                    metadata: MetadataRefreshMode::FullRefresh,
                    images: MetadataRefreshMode::Default,
                    replace_all_metadata: true,
                    replace_all_images: false,
                },
            },
            RefreshScope {
                root: f.movies.id,
                options: RefreshOptions::default(),
            },
        ]
    );
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn refresh_errors(pool: PgPool) {
    let f = common::fixture(pool).await;
    let heat = f.heat.id.as_uuid();
    let missing = uuid::Uuid::from_u128(99);
    for (token, uri, expected) in [
        (
            "erin-token",
            format!("/Items/{heat}/Refresh"),
            StatusCode::FORBIDDEN,
        ),
        (
            "admin-token",
            format!("/Items/{missing}/Refresh"),
            StatusCode::NOT_FOUND,
        ),
        (
            "admin-token",
            format!("/Items/{heat}/Refresh?metadataRefreshMode=Sometimes"),
            StatusCode::BAD_REQUEST,
        ),
        (
            "admin-token",
            format!("/Items/{heat}/Refresh?replaceAllImages=yes"),
            StatusCode::BAD_REQUEST,
        ),
        (
            "admin-token",
            format!("/Items/{heat}/Refresh?regenerateTrickplay=1"),
            StatusCode::BAD_REQUEST,
        ),
        (
            "admin-token",
            format!("/Items/{missing}/Refresh?imageRefreshMode=x"),
            StatusCode::BAD_REQUEST,
        ),
    ] {
        assert_eq!(refresh(&f, token, &uri).await, expected, "{token} {uri}");
    }
    assert!(f.scans.queued_refreshes().is_empty(), "nothing queued");
}
