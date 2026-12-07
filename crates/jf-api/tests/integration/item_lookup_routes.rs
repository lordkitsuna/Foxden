//! `ItemLookupController`: external id infos, remote searches (no
//! provider: empty) and applying a result.

use crate::common;

use axum::http::Method;
use axum::http::StatusCode;
use jf_core::MetadataRefreshMode;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn external_id_infos_follow_the_item_kind(pool: PgPool) {
    let f = common::fixture(pool).await;
    let uri = format!("/Items/{}/ExternalIdInfos", f.heat.id);
    let (status, body) = common::get(&f, "admin-token", &uri).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let infos: Vec<jf_model::generated::objects::ExternalIdInfo> =
        serde_json::from_str(&body).expect("the wire model");
    let keys: Vec<&str> = infos.iter().map(|info| info.key.as_str()).collect();
    assert_eq!(keys, ["Imdb", "TmdbCollection", "Tmdb"]);
    assert_eq!(
        common::get(&f, "erin-token", &uri).await.0,
        StatusCode::FORBIDDEN
    );
    let missing = format!("/Items/{}/ExternalIdInfos", uuid::Uuid::from_u128(99));
    assert_eq!(
        common::get(&f, "admin-token", &missing).await.0,
        StatusCode::NOT_FOUND
    );
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn remote_searches_find_nothing(pool: PgPool) {
    let f = common::fixture(pool).await;
    let query =
        json!({"SearchInfo": {"Name": "Heat", "Year": 1995}, "ItemId": f.heat.id.to_string()});
    for kind in [
        "Book",
        "BoxSet",
        "Movie",
        "MusicAlbum",
        "MusicArtist",
        "MusicVideo",
        "Series",
        "Trailer",
    ] {
        let uri = format!("/Items/RemoteSearch/{kind}");
        let (status, body) = common::post(&f, "erin-token", &uri, &query).await;
        assert_eq!((status, body.as_str()), (StatusCode::OK, "[]"), "{kind}");
    }
    let person = "/Items/RemoteSearch/Person";
    assert_eq!(
        common::post(&f, "erin-token", person, &query).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        common::post(&f, "admin-token", person, &query).await.1,
        "[]"
    );
    let (status, _) =
        common::post(&f, "admin-token", "/Items/RemoteSearch/Movie", &json!({})).await;
    assert_eq!(
        status,
        StatusCode::INTERNAL_SERVER_ERROR,
        "no SearchInfo: a null dereference"
    );
    let (status, _) = common::post(
        &f,
        "admin-token",
        "/Items/RemoteSearch/Movie",
        &json!({"SearchInfo": {"Year": "soon"}}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "a body that does not bind");
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn applying_a_result_sets_ids_and_queues_a_replacing_refresh(pool: PgPool) {
    let f = common::fixture(pool).await;
    let result = json!({"Name": "Heat", "ProviderIds": {"Tmdb": "949", "Imdb": null}});
    let uri = format!(
        "/Items/RemoteSearch/Apply/{}?replaceAllImages=false",
        f.heat.id
    );
    let (status, body) = common::post(&f, "admin-token", &uri, &result).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let heat = f
        .database
        .items()
        .get(f.heat.id)
        .await
        .expect("reads")
        .expect("stored");
    assert_eq!(heat.provider_ids.get("Tmdb"), Some("949"));
    assert_eq!(heat.provider_ids.len(), 1, "replaced, null dropped");
    let queued = f.scans.queued_refreshes();
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].root, f.heat.id);
    assert_eq!(queued[0].options.metadata, MetadataRefreshMode::FullRefresh);
    assert!(queued[0].options.replace_all_metadata);
    assert!(!queued[0].options.replace_all_images);
    let missing = format!("/Items/RemoteSearch/Apply/{}", uuid::Uuid::from_u128(99));
    assert_eq!(
        common::post(&f, "admin-token", &missing, &result).await.0,
        StatusCode::NOT_FOUND
    );
    let bad = format!(
        "/Items/RemoteSearch/Apply/{}?replaceAllImages=maybe",
        f.heat.id
    );
    assert_eq!(
        common::post(&f, "admin-token", &bad, &result).await.0,
        StatusCode::BAD_REQUEST
    );
    let (status, _) = common::send(&f, Method::POST, "erin-token", &uri, Some(&Value::Null)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}
