//! `GET /Items/Latest` through the API router: newest first, episodes
//! grouped by series, songs by album, played items hidden by default.

mod common;

use axum::http::StatusCode;
use chrono::Duration;
use chrono::Utc;
use jf_core::Item;
use jf_core::ItemKind;
use jf_core::Library;
use jf_core::LibraryOptions;
use jf_core::LibraryType;
use jf_core::MediaType;
use jf_model::generated::objects::BaseItemDto;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;

use common::Fixture;
use common::fixture;
use common::get;
use common::item;
use common::post;

/// A 200 list of DTOs, checked against the wire model.
async fn latest(f: &Fixture, token: &str, uri: &str) -> Value {
    let (status, body) = get(f, token, uri).await;
    assert_eq!(status, StatusCode::OK, "{uri}: {body}");
    serde_json::from_str::<Vec<BaseItemDto>>(&body).expect("a list of BaseItemDto");
    serde_json::from_str(&body).expect("JSON")
}

/// `(Name, ChildCount)` of each entry.
fn entries(list: &Value) -> Vec<(String, i64)> {
    list.as_array()
        .expect("a list")
        .iter()
        .map(|dto| {
            (
                dto["Name"].as_str().expect("name").to_owned(),
                dto["ChildCount"].as_i64().expect("a child count"),
            )
        })
        .collect()
}

/// Saves `child` under `parent` with its ancestors.
async fn save_under(f: &Fixture, child: &Item, parent: &Item) {
    let items = f.database.items();
    let mut ancestors = items.ancestors(parent.id).await.expect("ancestors");
    ancestors.insert(0, parent.id);
    items.save(child).await.expect("saves");
    items
        .set_ancestors(child.id, &ancestors)
        .await
        .expect("ancestors");
}

/// A library of `library_type` under the user root.
async fn add_library(f: &Fixture, name: &str, library_type: LibraryType) -> Item {
    let items = f.database.items();
    let user_root_id = items.ancestors(f.movies.id).await.expect("ancestors")[0];
    let user_root = items
        .get(user_root_id)
        .await
        .expect("reads")
        .expect("the user root");
    let path = format!("/data/root/default/{name}");
    let mut folder = item(ItemKind::CollectionFolder, &path, name, Some(&user_root));
    folder.links.top_parent_id = Some(folder.id);
    f.database
        .libraries()
        .insert(&Library {
            id: folder.id,
            name: name.to_owned(),
            library_type: Some(library_type),
            options: LibraryOptions::default(),
        })
        .await
        .expect("library");
    save_under(f, &folder, &user_root).await;
    folder
}

/// A playable item under `parent`, added `days_ago`.
fn media(kind: ItemKind, path: &str, name: &str, parent: &Item, days_ago: i64) -> Item {
    let mut media = item(kind, path, name, Some(parent));
    media.is_folder = false;
    media.media_type = Some(if kind == ItemKind::Audio {
        MediaType::Audio
    } else {
        MediaType::Video
    });
    media.dates.date_created = Utc::now() - Duration::days(days_ago);
    media
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn movies_newest_first_without_played(pool: PgPool) {
    let f = fixture(pool).await;
    let items = f.database.items();
    for (movie, days_ago) in [(&f.heat, 3), (&f.alien, 1), (&f.bluey, 2)] {
        let mut movie = movie.clone();
        movie.dates.date_created = Utc::now() - Duration::days(days_ago);
        items.save(&movie).await.expect("saves");
    }
    let all = latest(&f, "admin-token", "/Items/Latest").await;
    assert_eq!(
        entries(&all),
        [
            ("Alien".to_owned(), 0),
            ("Bluey".to_owned(), 0),
            ("Heat".to_owned(), 0)
        ]
    );
    let uri = format!("/UserItems/{}/UserData", f.alien.id);
    post(&f, "admin-token", &uri, &json!({"Played": true})).await;
    let unplayed = latest(&f, "admin-token", "/Items/Latest?limit=2").await;
    assert_eq!(
        entries(&unplayed),
        [("Bluey".to_owned(), 0), ("Heat".to_owned(), 0)],
        "played items hidden, two at most"
    );
    let played = latest(&f, "admin-token", "/Items/Latest?isPlayed=true").await;
    assert_eq!(entries(&played), [("Alien".to_owned(), 0)]);
    let erin = latest(&f, "erin-token", "/Items/Latest").await;
    assert_eq!(entries(&erin), [("Bluey".to_owned(), 0)], "her library");
    let admin = f.users[0];
    sqlx::query(
        "INSERT INTO user_preferences (user_id, kind, values) VALUES ($1, 'LatestItemExcludes', $2)",
    )
    .bind(admin)
    .bind(vec![f.kids.id.to_string()])
    .execute(f.database.pool())
    .await
    .expect("preference");
    let by_route = latest(&f, "admin-token", &format!("/Users/{admin}/Items/Latest")).await;
    assert_eq!(
        entries(&by_route),
        [("Heat".to_owned(), 0)],
        "Kids excluded"
    );
    let kids = latest(
        &f,
        "admin-token",
        &format!("/Items/Latest?parentId={}", f.kids.id),
    )
    .await;
    assert_eq!(
        entries(&kids),
        [("Bluey".to_owned(), 0)],
        "unless asked for"
    );
    let not_a_folder = latest(
        &f,
        "admin-token",
        &format!("/Items/Latest?parentId={}", f.heat.id),
    )
    .await;
    assert_eq!(
        not_a_folder, by_route,
        "a parent that is not a folder means the libraries"
    );
    let (status, _) = get(&f, "key-token", "/Items/Latest").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "no user");
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn episodes_group_by_series(pool: PgPool) {
    let f = fixture(pool).await;
    let shows = add_library(&f, "Shows", LibraryType::TvShows).await;
    let mut groups = Vec::new();
    for (name, episodes) in [("Andor", [1, 2, 3]), ("Severance", [4, 5, 40])] {
        let path = format!("/tv/{name}");
        let series = item(ItemKind::Series, &path, name, Some(&shows));
        save_under(&f, &series, &shows).await;
        for (number, days_ago) in episodes.into_iter().enumerate() {
            let path = format!("/tv/{name}/E{number}.mkv");
            let mut episode = media(
                ItemKind::Episode,
                &path,
                &format!("{name} {number}"),
                &series,
                days_ago,
            );
            episode.links.series_id = Some(series.id);
            save_under(&f, &episode, &series).await;
        }
        groups.push(series);
    }
    // The two series' newest episodes are 1 and 4 days old: everything
    // added in the last 4 days counts. Andor's three group under the
    // series; Severance's one stands for itself.
    let uri = format!("/Items/Latest?parentId={}&limit=2", shows.id);
    let list = latest(&f, "admin-token", &uri).await;
    assert_eq!(
        entries(&list),
        [("Andor".to_owned(), 3), ("Severance 0".to_owned(), 0)]
    );
    assert_eq!(list[0]["Type"], "Series");
    assert_eq!(list[1]["Type"], "Episode");
    let one = latest(
        &f,
        "admin-token",
        &format!("/Items/Latest?parentId={}&limit=1", shows.id),
    )
    .await;
    assert_eq!(
        entries(&one),
        [("Andor 0".to_owned(), 0)],
        "one group: only what is newer than its newest episode"
    );
    let flat = latest(
        &f,
        "admin-token",
        &format!(
            "/Items/Latest?parentId={}&limit=3&groupItems=false",
            shows.id
        ),
    )
    .await;
    assert_eq!(
        entries(&flat),
        [
            ("Andor 0".to_owned(), 0),
            ("Andor 1".to_owned(), 0),
            ("Andor 2".to_owned(), 0)
        ]
    );
    assert_eq!(groups.len(), 2, "two series");
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn songs_group_by_album(pool: PgPool) {
    let f = fixture(pool).await;
    let music = add_library(&f, "Music", LibraryType::Music).await;
    let artist = item(ItemKind::MusicArtist, "/music/Can", "Can", Some(&music));
    save_under(&f, &artist, &music).await;
    let album = item(
        ItemKind::MusicAlbum,
        "/music/Can/Tago Mago",
        "Tago Mago",
        Some(&artist),
    );
    save_under(&f, &album, &artist).await;
    let song = media(
        ItemKind::Audio,
        "/music/Can/Tago Mago/1.flac",
        "Paperhouse",
        &album,
        1,
    );
    save_under(&f, &song, &album).await;
    let loose = media(
        ItemKind::Audio,
        "/music/Can/single.flac",
        "Single",
        &artist,
        2,
    );
    save_under(&f, &loose, &artist).await;
    let other = media(
        ItemKind::Audio,
        "/music/Can/b-side.flac",
        "B-Side",
        &artist,
        3,
    );
    save_under(&f, &other, &artist).await;
    let uri = format!("/Items/Latest?parentId={}", music.id);
    let list = latest(&f, "admin-token", &uri).await;
    assert_eq!(
        entries(&list),
        [("Tago Mago".to_owned(), 1), ("Single".to_owned(), 0)],
        "an album even for one song; songs outside albums alone, and only \
         those newer than the cutoff (B-Side is older)"
    );
    let uri = format!("/UserItems/{}/UserData", song.id);
    post(&f, "admin-token", &uri, &json!({"Played": true})).await;
    let list = latest(
        &f,
        "admin-token",
        &format!("/Items/Latest?parentId={}", music.id),
    )
    .await;
    assert_eq!(
        entries(&list)[0],
        ("Tago Mago".to_owned(), 1),
        "music shows played songs"
    );
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn a_busy_series_does_not_crowd_out_the_others(pool: PgPool) {
    let f = fixture(pool).await;
    let shows = add_library(&f, "Shows", LibraryType::TvShows).await;
    for (name, days) in [("Andor", 1..=11), ("Severance", 12..=12)] {
        let path = format!("/tv/{name}");
        let series = item(ItemKind::Series, &path, name, Some(&shows));
        save_under(&f, &series, &shows).await;
        for days_ago in days {
            let path = format!("/tv/{name}/E{days_ago}.mkv");
            let name = format!("{name} {days_ago}");
            let mut episode = media(ItemKind::Episode, &path, &name, &series, days_ago);
            episode.links.series_id = Some(series.id);
            save_under(&f, &episode, &series).await;
        }
    }
    // Ten candidates (twice the limit, times five) would all be Andor's.
    let uri = format!("/Items/Latest?parentId={}&limit=2", shows.id);
    assert_eq!(
        entries(&latest(&f, "admin-token", &uri).await),
        [("Andor".to_owned(), 11), ("Severance 12".to_owned(), 0)]
    );
}
