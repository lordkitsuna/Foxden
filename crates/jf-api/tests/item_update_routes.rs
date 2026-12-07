//! `POST /Items/{itemId}` (`UpdateItem`).

mod common;

use axum::http::Method;
use axum::http::StatusCode;
use jf_core::Item;
use jf_core::ItemKind;
use jf_core::MetadataField;
use jf_core::MetadataRefreshMode;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;

use common::Fixture;

async fn item_json(f: &Fixture, item: &Item) -> Value {
    let (status, body) = common::get(f, "admin-token", &format!("/Items/{}", item.id)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    serde_json::from_str(&body).expect("JSON")
}

async fn update(f: &Fixture, token: &str, item: &Item, body: &Value) -> StatusCode {
    let uri = format!("/Items/{}", item.id);
    let (status, text) = common::post(f, token, &uri, body).await;
    assert!(
        text.is_empty() || status != StatusCode::NO_CONTENT,
        "{text}"
    );
    status
}

async fn stored(f: &Fixture, item: &Item) -> Item {
    f.database
        .items()
        .get(item.id)
        .await
        .expect("reads")
        .expect("stored")
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn the_editor_round_trip_saves_the_fields(pool: PgPool) {
    let f = common::fixture(pool).await;
    let mut dto = item_json(&f, &f.heat).await;
    dto["Name"] = json!("Heat (Director's Cut)");
    dto["ForcedSortName"] = json!("Heat 2");
    dto["OriginalTitle"] = json!("  ");
    dto["Overview"] = json!("Edited.");
    dto["Genres"] = json!(["Thriller", "Crime"]);
    dto["Tags"] = json!(["favourite"]);
    dto["Taglines"] = json!(["A Los Angeles crime saga"]);
    dto["Studios"] = json!([{"Name": "Warner Bros.", "Id": "00000000000000000000000000000000"}]);
    dto["ProviderIds"] = json!({"Tmdb": "949", "Imdb": ""});
    dto["OfficialRating"] = json!("R");
    dto["CommunityRating"] = json!(8.3);
    dto["PremiereDate"] = json!("1995-12-15T00:00:00.0000000Z");
    dto["LockData"] = json!(true);
    dto["LockedFields"] = json!(["Overview"]);
    dto["People"] = json!([
        {"Name": "Al Pacino", "Role": "Vincent Hanna", "Type": "Actor", "Id": "00000000000000000000000000000000"},
        {"Name": " ", "Type": "Actor", "Id": "00000000000000000000000000000000"},
        {"Name": "Michael Mann", "Type": "Director", "Id": "00000000000000000000000000000000"},
    ]);
    assert_eq!(
        update(&f, "admin-token", &f.heat, &dto).await,
        StatusCode::NO_CONTENT
    );
    let heat = stored(&f, &f.heat).await;
    assert_eq!(heat.names.name, "Heat (Director's Cut)");
    assert_eq!(
        heat.names.sort_name, "heat 0000000002",
        "from the forced sort name"
    );
    assert_eq!(heat.names.original_title, None, "blank is none");
    assert_eq!(heat.overview.as_deref(), Some("Edited."));
    assert_eq!(heat.values.genres, ["Thriller", "Crime"]);
    assert_eq!(heat.values.tags, ["favourite"]);
    assert_eq!(heat.tagline.as_deref(), Some("A Los Angeles crime saga"));
    assert_eq!(heat.values.studios, ["Warner Bros."]);
    assert_eq!(heat.provider_ids.get("Tmdb"), Some("949"));
    assert_eq!(heat.provider_ids.get("Imdb"), None, "empty ids are dropped");
    assert_eq!(heat.ratings.inherited_parental_rating_value, Some(17), "R");
    assert!(heat.is_locked);
    assert_eq!(heat.metadata.locked_fields, [MetadataField::Overview]);
    let people: Vec<(&str, &str)> = heat
        .people
        .iter()
        .map(|person| (person.name.as_str(), person.kind.as_str()))
        .collect();
    assert_eq!(
        people,
        [("Al Pacino", "Actor"), ("Michael Mann", "Director")]
    );
    assert!(heat.dates.date_last_saved.is_some());
    let shown = item_json(&f, &f.heat).await;
    assert_eq!(shown["Name"], "Heat (Director's Cut)");
    assert_eq!(shown["People"][0]["Role"], "Vincent Hanna");
    assert_eq!(shown["PremiereDate"], "1995-12-15T00:00:00.0000000Z");
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn absent_fields_follow_jellyfin(pool: PgPool) {
    let f = common::fixture(pool).await;
    let before = stored(&f, &f.heat).await;
    let body = json!({"Name": "Heat"});
    assert_eq!(
        update(&f, "admin-token", &f.heat, &body).await,
        StatusCode::NO_CONTENT
    );
    let heat = stored(&f, &f.heat).await;
    assert_eq!(heat.overview, None, "assigned: cleared");
    assert!(heat.values.genres.is_empty(), "assigned: cleared");
    assert_eq!(heat.dates.production_year, None, "assigned: cleared");
    assert_eq!(heat.values.tags, before.values.tags, "kept when absent");
    assert_eq!(heat.provider_ids, before.provider_ids, "kept when absent");
    assert_eq!(heat.people, before.people, "kept when absent");
}

/// The fixture's show with a season between the series and its episodes.
async fn show_with_season(f: &Fixture) -> (Item, Item, Vec<Item>) {
    let (series, episodes) = common::add_show(f).await;
    let mut season = common::item(
        ItemKind::Season,
        "/kids/Bluey Show/Season 1",
        "Season 1",
        Some(&series),
    );
    season.links.series_id = Some(series.id);
    season.index_number = Some(1);
    common::save_under(f, &season, &series).await;
    let mut moved = Vec::new();
    for mut episode in episodes {
        episode.links.parent_id = Some(season.id);
        episode.links.season_id = Some(season.id);
        episode.values.tags = vec!["Kids".to_owned(), "old".to_owned()];
        common::save_under(f, &episode, &season).await;
        moved.push(episode);
    }
    (series, season, moved)
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn series_edits_cascade_to_seasons_and_episodes(pool: PgPool) {
    let f = common::fixture(pool).await;
    let (mut series, season, episodes) = show_with_season(&f).await;
    series.values.tags = vec!["old".to_owned()];
    f.database.items().save(&series).await.expect("saves");
    let mut locked = episodes[1].clone();
    locked.metadata.locked_fields = vec![MetadataField::OfficialRating, MetadataField::Tags];
    f.database.items().save(&locked).await.expect("saves");
    let mut dto = item_json(&f, &series).await;
    dto["OfficialRating"] = json!("TV-Y7");
    dto["CustomRating"] = json!("TV-G");
    dto["Tags"] = json!(["kids", "new"]);
    assert_eq!(
        update(&f, "admin-token", &series, &dto).await,
        StatusCode::NO_CONTENT
    );
    let season = stored(&f, &season).await;
    assert_eq!(season.ratings.official_rating.as_deref(), Some("TV-Y7"));
    assert_eq!(season.values.tags, ["kids", "new"]);
    let first = stored(&f, &episodes[0]).await;
    assert_eq!(first.ratings.official_rating.as_deref(), Some("TV-Y7"));
    assert_eq!(first.ratings.custom_rating.as_deref(), Some("TV-G"));
    assert_eq!(
        first.values.tags,
        ["Kids", "new"],
        "old removed, kids added but the same ignoring case"
    );
    assert_eq!(
        first.ratings.inherited_parental_rating_value,
        Some(0),
        "the custom TV-G scores"
    );
    let second = stored(&f, &episodes[1]).await;
    assert_eq!(second.ratings.official_rating, None, "locked");
    assert_eq!(
        second.ratings.custom_rating.as_deref(),
        Some("TV-G"),
        "always"
    );
    assert_eq!(second.values.tags, ["Kids", "old"], "locked");
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn locking_a_folder_locks_everything_below(pool: PgPool) {
    let f = common::fixture(pool).await;
    let mut dto = item_json(&f, &f.movies).await;
    dto["LockData"] = json!(true);
    assert_eq!(
        update(&f, "admin-token", &f.movies, &dto).await,
        StatusCode::NO_CONTENT
    );
    assert!(stored(&f, &f.heat).await.is_locked);
    assert!(stored(&f, &f.alien).await.is_locked);
    assert!(!stored(&f, &f.bluey).await.is_locked, "another library");
    dto["LockData"] = json!(false);
    update(&f, "admin-token", &f.movies, &dto).await;
    assert!(!stored(&f, &f.heat).await.is_locked, "unlocked again");
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn a_display_order_change_queues_a_replacing_refresh(pool: PgPool) {
    let f = common::fixture(pool).await;
    let (series, _, _) = show_with_season(&f).await;
    let mut dto = item_json(&f, &series).await;
    dto["DisplayOrder"] = json!("");
    update(&f, "admin-token", &series, &dto).await;
    assert!(
        f.scans.queued_refreshes().is_empty(),
        "none and empty match"
    );
    dto["DisplayOrder"] = json!("absolute");
    dto["Status"] = json!("ended");
    update(&f, "admin-token", &series, &dto).await;
    let queued = f.scans.queued_refreshes();
    assert_eq!(queued.len(), 1, "{queued:?}");
    assert_eq!(queued[0].root, series.id);
    assert_eq!(queued[0].options.metadata, MetadataRefreshMode::FullRefresh);
    assert!(queued[0].options.replace_all_metadata);
    let stored_series = stored(&f, &series).await.series.expect("series data");
    assert_eq!(stored_series.status, Some(jf_core::SeriesStatus::Ended));
    assert_eq!(stored_series.display_order.as_deref(), Some("absolute"));
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn update_errors(pool: PgPool) {
    let f = common::fixture(pool).await;
    let (series, _, _) = show_with_season(&f).await;
    let missing = Item::new(
        jf_core::ItemId::from_uuid(uuid::Uuid::from_u128(99)),
        ItemKind::Movie,
        "x",
    );
    let name = json!({"Name": "x"});
    assert_eq!(
        update(&f, "erin-token", &f.heat, &name).await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        update(&f, "admin-token", &missing, &name).await,
        StatusCode::NOT_FOUND
    );
    let bad_status = json!({"Name": "Bluey Show", "Status": "Paused"});
    assert_eq!(
        update(&f, "admin-token", &series, &bad_status).await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        stored(&f, &series).await.names.name,
        "Bluey Show",
        "unchanged"
    );
    assert_eq!(
        update(
            &f,
            "admin-token",
            &f.heat,
            &json!({"Name": "Heat", "Status": "Paused"})
        )
        .await,
        StatusCode::NO_CONTENT,
        "a status only matters for a series"
    );
    let (status, body) = common::send(
        &f,
        Method::POST,
        "admin-token",
        &format!("/Items/{}", f.heat.id),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNSUPPORTED_MEDIA_TYPE,
        "no body and no JSON content type: {body}"
    );
}
