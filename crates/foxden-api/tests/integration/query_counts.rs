//! A page of one item and a page of every item run the same number of SQL
//! statements on every list endpoint (no per-item queries).

use crate::common;

use std::path::Path;

use axum::body::Body;
use axum::http::Method;
use axum::http::Request;
use axum::http::StatusCode;
use chrono::Utc;
use foxden_core::Item;
use foxden_core::ItemKind;
use foxden_core::ItemPerson;
use foxden_core::LibraryType;
use foxden_core::MediaType;
use foxden_core::PathCase;
use foxden_core::PersonKind;
use foxden_core::UserItemData;
use foxden_library::build::SortSettings;
use foxden_library::scan;
use foxden_library::scan::ByNameSettings;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;
use tower::ServiceExt;

use common::Fixture;
use common::query_counter;

fn id(item: &Item) -> String {
    item.id.as_uuid().simple().to_string()
}

fn person(name: &str, kind: PersonKind) -> ItemPerson {
    ItemPerson {
        id: foxden_core::person_id(name, Path::new("/data"), PathCase::Insensitive),
        name: name.to_owned(),
        kind,
        role: None,
        sort_order: None,
        image_url: None,
    }
}

/// The libraries batches go into.
struct Libraries {
    tv: Item,
    music: Item,
}

/// What a batch added.
struct Batch {
    movies: Vec<Item>,
    series: Item,
    song: Item,
}

async fn libraries(f: &Fixture) -> Libraries {
    Libraries {
        tv: common::add_library(f, "TV", LibraryType::TvShows).await,
        music: common::add_library(f, "Music", LibraryType::Music).await,
    }
}

/// Batch `batch` of the same shape: four movies with genres, studios,
/// people and user data, two shows of two seasons with two episodes (the
/// first of each played), and an artist with an album of four songs.
async fn add_batch(f: &Fixture, libraries: &Libraries, batch: u32) -> Batch {
    let movies = add_movies(f, batch).await;
    let series = add_shows(f, libraries, batch).await;
    let song = add_music(f, libraries, batch).await;
    refresh_by_name(f).await;
    Batch {
        movies,
        series,
        song,
    }
}

async fn add_movies(f: &Fixture, batch: u32) -> Vec<Item> {
    let mut movies = Vec::new();
    for number in 1..=4 {
        let path = format!("/movies/Film {batch}-{number}.mkv");
        let mut movie = common::item(
            ItemKind::Movie,
            &path,
            &format!("Film {batch}-{number}"),
            Some(&f.movies),
        );
        movie.is_folder = false;
        movie.media_type = Some(MediaType::Video);
        movie.run_time_ticks = Some(60_000_000_000);
        movie.values.genres = vec![format!("Genre {batch}-{number}"), "Drama".to_owned()];
        movie.values.studios = vec![format!("Studio {batch}-{number}")];
        movie.people = vec![
            person(&format!("Actor {batch}-{number}"), PersonKind::Actor),
            person("Director", PersonKind::Director),
        ];
        common::save_under(f, &movie, &f.movies).await;
        let mut data = UserItemData::new(movie.user_data_key.clone());
        data.playback_position_ticks = 6_000_000_000;
        data.is_favorite = number % 2 == 0;
        data.last_played_date = Some(Utc::now());
        f.database
            .user_data()
            .save(f.users[0], &data)
            .await
            .expect("saves");
        movies.push(movie);
    }
    movies
}

/// Two shows; the first.
async fn add_shows(f: &Fixture, libraries: &Libraries, batch: u32) -> Item {
    let mut first_series = None;
    for show in 1..=2 {
        let path = format!("/tv/Show {batch}-{show}");
        let series = common::item(
            ItemKind::Series,
            &path,
            &format!("Show {batch}-{show}"),
            Some(&libraries.tv),
        );
        common::save_under(f, &series, &libraries.tv).await;
        add_seasons(f, &series, &path).await;
        first_series.get_or_insert(series);
    }
    first_series.expect("a series")
}

/// An artist with an album of four songs; the first song.
async fn add_music(f: &Fixture, libraries: &Libraries, batch: u32) -> Item {
    let path = format!("/music/Band {batch}");
    let artist = common::item(
        ItemKind::MusicArtist,
        &path,
        &format!("Band {batch}"),
        Some(&libraries.music),
    );
    common::save_under(f, &artist, &libraries.music).await;
    let album = common::item(
        ItemKind::MusicAlbum,
        &format!("{path}/Album"),
        "Album",
        Some(&artist),
    );
    common::save_under(f, &album, &artist).await;
    let mut songs = Vec::new();
    for number in 1..=4 {
        let song_path = format!("{path}/Album/{number}.flac");
        let mut song = common::item(
            ItemKind::Audio,
            &song_path,
            &format!("Song {batch}-{number}"),
            Some(&album),
        );
        song.is_folder = false;
        song.media_type = Some(MediaType::Audio);
        song.values.genres = vec!["Rock".to_owned()];
        song.values.artists = vec![format!("Band {batch}")];
        song.values.album_artists = vec![format!("Band {batch}")];
        song.audio = Some(foxden_core::AudioData {
            album: Some("Album".to_owned()),
            ..foxden_core::AudioData::default()
        });
        common::save_under(f, &song, &album).await;
        songs.push(song);
    }
    songs.remove(0)
}

async fn refresh_by_name(f: &Fixture) {
    let sort = SortSettings::default();
    let settings = ByNameSettings {
        data_dir: Path::new("/data"),
        path_case: PathCase::Insensitive,
        sort: &sort,
        now: Utc::now(),
    };
    scan::refresh_by_name_items(&f.database, &settings)
        .await
        .expect("refreshes");
}

/// Two seasons of two episodes under `series`; the first episode played.
async fn add_seasons(f: &Fixture, series: &Item, path: &str) {
    for season_number in 1..=2 {
        let season_path = format!("{path}/Season {season_number}");
        let mut season = common::item(
            ItemKind::Season,
            &season_path,
            &format!("Season {season_number}"),
            Some(series),
        );
        season.index_number = Some(season_number);
        season.links.series_id = Some(series.id);
        common::save_under(f, &season, series).await;
        for episode_number in 1..=2 {
            let episode_path = format!("{season_path}/E{episode_number}.mkv");
            let mut episode = common::item(
                ItemKind::Episode,
                &episode_path,
                &format!("E{episode_number}"),
                Some(&season),
            );
            episode.is_folder = false;
            episode.media_type = Some(MediaType::Video);
            episode.index_number = Some(episode_number);
            episode.parent_index_number = Some(season_number);
            episode.links.series_id = Some(series.id);
            episode.links.season_id = Some(season.id);
            common::save_under(f, &episode, &season).await;
            if season_number == 1 && episode_number == 1 {
                let mut data = UserItemData::new(episode.user_data_key.clone());
                data.played = true;
                data.last_played_date = Some(Utc::now());
                f.database
                    .user_data()
                    .save(f.users[0], &data)
                    .await
                    .expect("saves");
            }
        }
    }
}

/// The statements a GET runs, and how many items it returned.
async fn statements(f: &Fixture, uri: &str) -> (usize, usize) {
    let ((status, body), count) =
        query_counter::count_queries(common::send(f, Method::GET, "admin-token", uri, None)).await;
    assert_eq!(status, StatusCode::OK, "{uri}: {body}");
    let value: Value = serde_json::from_str(&body).expect("JSON");
    let items = value
        .get("Items")
        .or_else(|| value.get("SearchHints"))
        .unwrap_or(&value);
    let returned = items.as_array().map_or(0, Vec::len);
    (count, returned)
}

#[foxden_test_database::test]
async fn list_endpoints_run_the_same_queries_for_more_items(pool: PgPool) {
    let f = common::fixture(pool).await;
    let libraries = libraries(&f).await;
    let first = add_batch(&f, &libraries, 1).await;
    let ids: Vec<String> = first.movies.iter().map(id).collect();
    let (status, text) = common::post(
        &f,
        "admin-token",
        "/Playlists",
        &json!({"Name": "All", "Ids": ids}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let playlist: Value = serde_json::from_str(&text).expect("JSON");
    let playlist = playlist["Id"].as_str().expect("an id").to_owned();
    let uris = uris(&f, &playlist, &first);
    let mut before = Vec::new();
    for uri in &uris {
        before.push(statements(&f, uri).await);
    }
    let second = add_batch(&f, &libraries, 2).await;
    add_seasons(&f, &first.series, "/tv/Show 1-1/More").await;
    let more: Vec<String> = second.movies.iter().map(id).collect();
    let add = format!("/Playlists/{playlist}/Items?ids={}", more.join(","));
    assert_eq!(
        common::send(&f, Method::POST, "admin-token", &add, None)
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    for (uri, (count, items)) in uris.iter().zip(before) {
        let (after, more_items) = statements(&f, uri).await;
        assert!(more_items > items, "{uri}: {items} then {more_items} items");
        assert!(count > 0, "{uri}: no statements counted");
        assert_eq!(
            count, after,
            "{uri}: {count} statements for {items} items, {after} for {more_items}"
        );
    }
}

/// The list requests, every item on one page with every field.
fn uris(f: &Fixture, playlist: &str, batch: &Batch) -> Vec<String> {
    let admin = f.users[0].simple();
    let fields = "fields=Genres,Studios,People,Overview,ChildCount,RecursiveItemCount,\
                  SortName,Path,ParentId,CanDelete,CanDownload,PrimaryImageAspectRatio,\
                  DateCreated,Tags,ProviderIds,MediaSourceCount,SpecialFeatureCount";
    let user = format!("userId={admin}&limit=1000&{fields}");
    let series = id(&batch.series);
    vec![
        format!("/Items?{user}&recursive=true"),
        format!("/Items?{user}&recursive=true&includeItemTypes=Episode"),
        format!("/Items?{user}&recursive=true&includeItemTypes=Audio,MusicAlbum,MusicArtist"),
        format!("/Items?{user}&parentId={playlist}"),
        format!("/Items/Latest?{user}&groupItems=false"),
        format!("/UserItems/Resume?{user}"),
        format!("/Shows/NextUp?{user}"),
        format!("/Shows/{series}/Episodes?{user}"),
        format!("/Genres?{user}"),
        format!("/Studios?{user}"),
        format!("/Persons?{user}"),
        format!("/Artists?{user}"),
        format!("/Search/Hints?userId={admin}&searchTerm=s&limit=1000"),
        format!("/Items/Suggestions?userId={admin}&limit=1000"),
        format!("/Playlists/{playlist}/Items?{user}"),
        format!("/Songs/{}/InstantMix?{user}", id(&batch.song)),
    ]
}

/// An image request reads its item once, outside a snapshot and without
/// the lists an image does not need: the matching id, the item, its
/// artists, its images and its hidden images (it ran eight or more
/// before).
#[foxden_test_database::test]
async fn an_image_request_reads_its_item_once(pool: PgPool) {
    let f = common::fixture(pool).await;
    let uri = format!("/Items/{}/Images/Primary", id(&f.heat));
    let request = Request::builder()
        .method(Method::GET)
        .uri(uri.as_str())
        .body(Body::empty())
        .expect("request");
    let (response, count) = query_counter::count_queries(f.app.clone().oneshot(request)).await;
    let status = response.expect("infallible").status();
    assert_eq!(status, StatusCode::NOT_FOUND, "Heat has no poster");
    assert!(count > 0, "no statements counted");
    assert!(
        count <= 5,
        "{count} statements for an anonymous image request"
    );
}
