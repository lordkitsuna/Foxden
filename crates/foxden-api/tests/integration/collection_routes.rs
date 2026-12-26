//! `POST /Collections` and collection items, through the API router.

use crate::common;

use axum::http::Method;
use axum::http::StatusCode;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use serde_json::Value;
use sqlx::PgPool;

use common::Fixture;

fn id(item: &Item) -> String {
    item.id.as_uuid().simple().to_string()
}

async fn request(f: &Fixture, method: Method, token: &str, uri: &str) -> (StatusCode, String) {
    common::send(f, method, token, uri, None).await
}

/// Creates a collection; its id.
async fn create(f: &Fixture, uri: &str) -> ItemId {
    let (status, body) = request(f, Method::POST, "admin-token", uri).await;
    assert_eq!(status, StatusCode::OK, "{uri}: {body}");
    let result: Value = serde_json::from_str(&body).expect("JSON");
    let id = result["Id"]
        .as_str()
        .expect("an id")
        .parse()
        .expect("a GUID");
    ItemId::from_uuid(id)
}

/// The fixture with collection management for the administrator (an
/// administrator needs it too, as in Jellyfin).
async fn managed(pool: PgPool) -> Fixture {
    let f = Box::pin(common::fixture(pool)).await;
    sqlx::query("UPDATE users SET enable_collection_management = true WHERE id = $1")
        .bind(f.users[0])
        .execute(f.database.pool())
        .await
        .expect("grants");
    f
}

async fn children(f: &Fixture, collection: ItemId) -> Vec<ItemId> {
    f.database
        .linked_children()
        .children(collection)
        .await
        .expect("reads")
}

#[foxden_test_database::test]
async fn create_add_remove(pool: PgPool) {
    let f = Box::pin(managed(pool)).await;
    let uri = format!(
        "/Collections?name=Crime&ids={},{}&isLocked=true",
        id(&f.heat),
        id(&f.alien)
    );
    let crime = create(&f, &uri).await;
    let stored = f
        .database
        .items()
        .get(crime)
        .await
        .expect("reads")
        .expect("stored");
    assert_eq!(
        (stored.kind, stored.names.name.as_str(), stored.is_locked),
        (ItemKind::BoxSet, "Crime", true)
    );
    assert!(
        stored
            .path
            .as_deref()
            .is_some_and(|path| path.ends_with("data/collections/Crime [boxset]"))
    );
    let libraries = f.database.libraries().all().await.expect("reads");
    let library = libraries
        .iter()
        .find(|library| library.name == "Collections")
        .expect("made");
    assert_eq!(stored.links.parent_id, Some(library.id));
    assert_eq!(children(&f, crime).await, [f.heat.id, f.alien.id]);
    let same = create(&f, &format!("/Collections?name=Crime&ids={}", id(&f.bluey))).await;
    assert_eq!(same, crime, "the same name: the same collection");
    let kept = f
        .database
        .items()
        .get(crime)
        .await
        .expect("reads")
        .expect("stored");
    assert!(kept.is_locked, "the existing collection, not a new one");
    assert_eq!(
        children(&f, crime).await,
        [f.heat.id, f.alien.id, f.bluey.id],
        "items kept"
    );
    let crime_id = crime.as_uuid().simple();
    let add = format!("/Collections/{crime_id}/Items?ids={}", id(&f.heat));
    assert_eq!(
        request(&f, Method::POST, "admin-token", &add).await.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(children(&f, crime).await.len(), 3, "no repeats");
    let remove = format!("/Collections/{crime_id}/Items?ids={}", id(&f.alien));
    assert_eq!(
        request(&f, Method::DELETE, "admin-token", &remove).await.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(children(&f, crime).await, [f.heat.id, f.bluey.id]);
    let second = create(&f, "/Collections?name=Empty").await;
    assert!(children(&f, second).await.is_empty());
    let libraries = f.database.libraries().all().await.expect("reads");
    assert_eq!(
        libraries
            .iter()
            .filter(|library| library.name.starts_with("Collections"))
            .count(),
        1
    );
}

#[foxden_test_database::test]
async fn requests_checked(pool: PgPool) {
    let f = Box::pin(managed(pool)).await;
    let (status, _) = request(&f, Method::POST, "erin-token", "/Collections?name=X").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "collection management only");
    let unknown = "/Collections?name=X&ids=00000000000000000000000000000001";
    assert_eq!(
        request(&f, Method::POST, "admin-token", unknown).await.0,
        StatusCode::BAD_REQUEST
    );
    let libraries = f.database.libraries().all().await.expect("reads");
    assert!(
        libraries
            .iter()
            .all(|library| library.name != "Collections"),
        "nothing made"
    );
    let malformed = "/Collections?name=X&ids=nope";
    assert_eq!(
        request(&f, Method::POST, "admin-token", malformed).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        request(&f, Method::POST, "admin-token", "/Collections")
            .await
            .0,
        StatusCode::BAD_REQUEST,
        "no name"
    );
    let collection = create(&f, "/Collections?name=X").await.as_uuid().simple();
    let no_ids = format!("/Collections/{collection}/Items");
    assert_eq!(
        request(&f, Method::POST, "admin-token", &no_ids).await.0,
        StatusCode::BAD_REQUEST
    );
    let not_box_set = format!("/Collections/{}/Items?ids={}", id(&f.heat), id(&f.alien));
    assert_eq!(
        request(&f, Method::POST, "admin-token", &not_box_set)
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        request(&f, Method::DELETE, "admin-token", &not_box_set)
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    let missing_item =
        format!("/Collections/{collection}/Items?ids=00000000000000000000000000000001");
    assert_eq!(
        request(&f, Method::POST, "admin-token", &missing_item)
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
}

#[foxden_test_database::test]
async fn collections_take_the_least_restrictive_rating(pool: PgPool) {
    let f = Box::pin(managed(pool)).await;
    for (movie, rating) in [(&f.heat, "R"), (&f.alien, "PG")] {
        let mut rated = movie.clone();
        rated.ratings.official_rating = Some(rating.to_owned());
        f.database.items().save(&rated).await.expect("saves");
    }
    let uri = format!(
        "/Collections?name=Rated&ids={},{}",
        id(&f.heat),
        id(&f.alien)
    );
    let rated = create(&f, &uri).await;
    let stored = f
        .database
        .items()
        .get(rated)
        .await
        .expect("reads")
        .expect("stored");
    assert_eq!(stored.ratings.official_rating.as_deref(), Some("PG"));
    assert!(
        stored.ratings.inherited_parental_rating_value.is_some(),
        "scored"
    );
}

/// Deleting a collection (`BoxSet.CanDelete`): its folder in the server's
/// data folder goes, the items in it stay, on disk and in the library.
#[foxden_test_database::test]
async fn deleting_a_collection_keeps_its_items(pool: PgPool) {
    let f = Box::pin(managed(pool)).await;
    let uri = format!("/Collections?name=Crime&ids={}", id(&f.heat));
    let crime = create(&f, &uri).await;
    let stored = f
        .database
        .items()
        .get(crime)
        .await
        .expect("reads")
        .expect("stored");
    let folder = std::path::PathBuf::from(stored.path.as_deref().expect("a path"));
    std::fs::create_dir_all(&folder).expect("the collection's folder");
    std::fs::write(folder.join("collection.xml"), b"<Item/>").expect("a file");
    let delete = format!("/Items/{}", crime.as_uuid().simple());
    let (status, body) = request(&f, Method::DELETE, "admin-token", &delete).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert!(!folder.exists(), "its own folder goes");
    let items = f.database.items();
    assert!(
        items.get(crime).await.expect("reads").is_none(),
        "gone from the library"
    );
    assert!(
        items.get(f.heat.id).await.expect("reads").is_some(),
        "the movie in it stays"
    );
}
