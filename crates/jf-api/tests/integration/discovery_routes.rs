//! `/Trailers`, `/Items/Suggestions`, `/Movies/Recommendations` and the
//! similar items routes through the API router.

use crate::common;

use std::path::Path;

use axum::http::StatusCode;
use jf_core::ItemKind;
use jf_core::ItemPerson;
use jf_core::PathCase;
use jf_core::PersonKind;
use jf_model::generated::objects::RecommendationDto;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn trailers_are_items_of_one_kind(pool: PgPool) {
    let f = common::fixture(pool).await;
    let mut trailer = common::item(
        ItemKind::Trailer,
        "/movies/Dune.mkv",
        "Dune Trailer",
        Some(&f.movies),
    );
    trailer.is_folder = false;
    common::save_under(&f, &trailer, &f.movies).await;
    let all = common::list(&f, "admin-token", "/Trailers?recursive=true").await;
    assert_eq!(common::names(&all), ["Dune Trailer"]);
    let asked = common::list(
        &f,
        "admin-token",
        "/Trailers?recursive=true&includeItemTypes=Movie",
    )
    .await;
    assert_eq!(common::names(&asked), ["Dune Trailer"], "the kind is fixed");
    assert!(
        common::names(&common::list(&f, "erin-token", "/Trailers?recursive=true").await).is_empty()
    );
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn suggestions_are_random_visible_items(pool: PgPool) {
    let f = common::fixture(pool).await;
    let mut missing = common::item(
        ItemKind::Movie,
        "/movies/Missing.mkv",
        "Missing",
        Some(&f.movies),
    );
    missing.is_folder = false;
    missing.is_virtual = true;
    common::save_under(&f, &missing, &f.movies).await;
    let mut all =
        common::names(&common::list(&f, "admin-token", "/Items/Suggestions?type=Movie").await)
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>();
    all.sort();
    assert_eq!(all, ["Alien", "Bluey", "Heat"], "no missing items");
    let erin = common::list(&f, "erin-token", "/Items/Suggestions?type=Movie").await;
    assert_eq!(common::names(&erin), ["Bluey"], "the caller's restrictions");
    let by_route = format!("/Users/{}/Suggestions?type=Movie", f.users[1]);
    assert_eq!(
        common::names(&common::list(&f, "admin-token", &by_route).await),
        ["Bluey"]
    );
    let one = common::list(&f, "admin-token", "/Items/Suggestions?type=Movie&limit=1").await;
    assert_eq!(common::names(&one).len(), 1);
    assert_eq!(one["TotalRecordCount"], 1, "no total unless asked");
    let counted = common::list(
        &f,
        "admin-token",
        "/Items/Suggestions?type=Movie&limit=1&enableTotalRecordCount=true",
    )
    .await;
    assert_eq!(counted["TotalRecordCount"], 3);
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn recommendations_follow_plays_and_likes(pool: PgPool) {
    let f = common::fixture(pool).await;
    let mut heat = f.heat.clone();
    heat.people = ["Al Pacino", "Michael Mann"]
        .into_iter()
        .zip([PersonKind::Actor, PersonKind::Director])
        .map(|(name, kind)| ItemPerson {
            id: jf_core::person_id(name, Path::new("/data"), PathCase::Insensitive),
            name: name.to_owned(),
            kind,
            role: None,
            sort_order: None,
            image_url: None,
        })
        .collect();
    f.database.items().save(&heat).await.expect("saves");
    let uri = |id: jf_core::ItemId| format!("/UserItems/{id}/UserData");
    common::post(
        &f,
        "admin-token",
        &uri(heat.id),
        &json!({"Played": true, "LastPlayedDate": "2024-01-01T00:00:00Z"}),
    )
    .await;
    common::post(&f, "admin-token", &uri(f.alien.id), &json!({"Likes": true})).await;
    let (status, body) = common::get(&f, "admin-token", "/Movies/Recommendations").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    serde_json::from_str::<Vec<RecommendationDto>>(&body).expect("RecommendationDtos");
    let rows: Value = serde_json::from_str(&body).expect("JSON");
    let summary: Vec<(String, String)> = rows
        .as_array()
        .expect("rows")
        .iter()
        .map(|row| {
            (
                row["RecommendationType"].as_str().expect("type").to_owned(),
                row["BaselineItemName"].as_str().expect("name").to_owned(),
            )
        })
        .collect();
    let expected = [
        ("SimilarToRecentlyPlayed", "Heat"),
        ("SimilarToLikedItem", "Alien"),
        ("HasDirectorFromRecentlyPlayed", "Michael Mann"),
        ("HasActorFromRecentlyPlayed", "Al Pacino"),
        ("HasActorFromRecentlyPlayed", "Michael Mann"),
    ];
    let expected: Vec<(String, String)> = expected
        .iter()
        .map(|(kind, name)| ((*kind).to_owned(), (*name).to_owned()))
        .collect();
    assert_eq!(summary, expected, "five rows, by kind");
    assert_eq!(
        rows[0]["CategoryId"],
        heat.id.as_uuid().simple().to_string()
    );
    let director_row = &rows[2]["Items"];
    assert_eq!(
        director_row.as_array().expect("items").len(),
        1,
        "his one movie"
    );
    let two = common::get(&f, "admin-token", "/Movies/Recommendations?categoryLimit=2").await;
    let two: Value = serde_json::from_str(&two.1).expect("JSON");
    assert_eq!(two.as_array().expect("rows").len(), 2);
}

/// `(RecommendationType, BaselineItemName)` of each row.
fn rows(body: &str) -> Vec<(String, String)> {
    let rows: Value = serde_json::from_str(body).expect("JSON");
    rows.as_array()
        .expect("rows")
        .iter()
        .map(|row| {
            (
                row["RecommendationType"].as_str().expect("type").to_owned(),
                row["BaselineItemName"].as_str().expect("name").to_owned(),
            )
        })
        .collect()
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn recently_played_rows_come_first_and_twice(pool: PgPool) {
    let f = common::fixture(pool).await;
    let mut heat = f.heat.clone();
    heat.people = vec![ItemPerson {
        id: jf_core::person_id("Al Pacino", Path::new("/data"), PathCase::Insensitive),
        name: "Al Pacino".to_owned(),
        kind: PersonKind::Actor,
        role: None,
        sort_order: None,
        image_url: None,
    }];
    f.database.items().save(&heat).await.expect("saves");
    for (movie, day) in [(&f.bluey, "01"), (&f.alien, "02"), (&f.heat, "03")] {
        let uri = format!("/UserItems/{}/UserData", movie.id);
        let update = json!({"Played": true, "LastPlayedDate": format!("2024-01-{day}T00:00:00Z")});
        common::post(&f, "admin-token", &uri, &update).await;
    }
    let heat = format!("/UserItems/{}/UserData", f.heat.id);
    common::post(&f, "admin-token", &heat, &json!({"Likes": true})).await;
    let (_, body) = common::get(&f, "admin-token", "/Movies/Recommendations?categoryLimit=2").await;
    let pair: Vec<String> = rows(&body).into_iter().map(|row| row.0).collect();
    assert_eq!(
        pair,
        ["SimilarToRecentlyPlayed", "SimilarToRecentlyPlayed"],
        "the recently played source has two turns"
    );
    let (_, body) = common::get(
        &f,
        "admin-token",
        "/Movies/Recommendations?categoryLimit=10",
    )
    .await;
    let all = rows(&body);
    let names: Vec<&str> = all.iter().map(|row| row.1.as_str()).collect();
    assert_eq!(
        names,
        ["Heat", "Alien", "Bluey", "Al Pacino"],
        "latest played first; Bluey (from a second round) sorted before the actor row"
    );
    assert!(
        all.iter().all(|row| row.0 != "SimilarToLikedItem"),
        "Heat is liked but played, so not a liked row: {all:?}"
    );
}

/// Similar items: the same kind, a shared genre, a shared tag when the
/// item has tags, never the item itself; none for episodes.
#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn similar_items_share_genres_and_tags(pool: PgPool) {
    let f = common::fixture(pool).await;
    let mut heat = f.heat.clone();
    heat.values.genres = vec!["Crime".to_owned(), "Drama".to_owned()];
    f.database.items().save(&heat).await.expect("saves");
    let mut alien = f.alien.clone();
    alien.values.genres = vec!["Horror".to_owned()];
    f.database.items().save(&alien).await.expect("saves");
    let mut ronin = common::item(
        ItemKind::Movie,
        "/movies/Ronin.mkv",
        "Ronin",
        Some(&f.movies),
    );
    ronin.is_folder = false;
    ronin.values.genres = vec!["crime".to_owned()];
    common::save_under(&f, &ronin, &f.movies).await;
    let heat_id = heat.id.as_uuid().simple();
    for path in ["Items", "Movies", "Trailers"] {
        let similar = common::list(
            &f,
            "admin-token",
            &format!("/{path}/{heat_id}/Similar?limit=12&fields=PrimaryImageAspectRatio,CanDelete"),
        )
        .await;
        assert_eq!(common::names(&similar), ["Ronin"], "{path}");
        assert_eq!(similar["TotalRecordCount"], 1);
    }
    let none = common::list(
        &f,
        "admin-token",
        &format!("/Items/{heat_id}/Similar?limit=0"),
    )
    .await;
    assert!(common::names(&none).is_empty(), "limit 0");

    heat.values.tags = vec!["Heist".to_owned()];
    f.database.items().save(&heat).await.expect("saves");
    let tagged = common::list(&f, "admin-token", &format!("/Items/{heat_id}/Similar")).await;
    assert!(common::names(&tagged).is_empty(), "Ronin has no such tag");
    ronin.values.tags = vec!["heist".to_owned()];
    f.database.items().save(&ronin).await.expect("saves");
    let tagged = common::list(&f, "admin-token", &format!("/Items/{heat_id}/Similar")).await;
    assert_eq!(common::names(&tagged), ["Ronin"]);

    let (_, episodes) = common::add_show(&f).await;
    let episode = common::list(
        &f,
        "admin-token",
        &format!("/Items/{}/Similar", episodes[0].id.as_uuid().simple()),
    )
    .await;
    assert_eq!(episode["TotalRecordCount"], 0, "episodes have none");
    let (status, _) = common::get(
        &f,
        "admin-token",
        &format!("/Items/{}/Similar", Uuid::new_v4().simple()),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
