//! `ItemRepository`: round trips, side tables, ancestors, delete.

use chrono::DateTime;
use chrono::TimeZone;
use chrono::Utc;
use foxden_core::AudioData;
use foxden_core::BoxSetData;
use foxden_core::EpisodeData;
use foxden_core::ExtraType;
use foxden_core::FileData;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::MediaType;
use foxden_core::MetadataField;
use foxden_core::PathCase;
use foxden_core::SeriesData;
use foxden_core::SeriesStatus;
use foxden_db::Database;
use sqlx::PgPool;

fn at(seconds: i64) -> DateTime<Utc> {
    Utc.timestamp_opt(1_700_000_000 + seconds, 0)
        .single()
        .expect("a valid timestamp")
}

fn id(kind: ItemKind, path: &str) -> ItemId {
    ItemId::from_key(kind, path, "/config", PathCase::Sensitive)
        .expect("test kinds have a .NET type")
}

/// An item with dates truncated to whole seconds (Postgres keeps
/// microseconds; `Utc::now()` has nanoseconds).
fn item(kind: ItemKind, path: &str, name: &str) -> Item {
    let mut item = Item::new(id(kind, path), kind, name);
    item.path = Some(path.to_owned());
    item.dates.date_created = at(0);
    item.dates.date_modified = at(1);
    item
}

async fn database(pool: PgPool) -> Database {
    Database::from_pool(pool)
        .await
        .expect("migrations apply to the test database")
}

#[foxden_test_database::test]
async fn every_field_round_trips(pool: PgPool) {
    let db = database(pool).await;
    let items = db.items();
    let library = item(ItemKind::CollectionFolder, "/tv", "Shows");
    let series = item(ItemKind::Series, "/tv/The Expanse", "The Expanse");
    let season = item(ItemKind::Season, "/tv/The Expanse/Season 01", "Season 1");
    for folder in [&library, &series, &season] {
        items.save(folder).await.unwrap();
    }

    let mut episode = item(
        ItemKind::Episode,
        "/tv/The Expanse/Season 01/S01E01-E02 Dulcinea.mkv",
        "Dulcinea",
    );
    episode.links.parent_id = Some(season.id);
    episode.links.top_parent_id = Some(library.id);
    episode.links.series_id = Some(series.id);
    episode.links.season_id = Some(season.id);
    episode.names.original_title = Some("Dulcinea".to_owned());
    episode.names.forced_sort_name = Some("001".to_owned());
    episode.is_virtual = false;
    episode.is_locked = true;
    episode.media_type = Some(MediaType::Video);
    episode.presentation_unique_key = Some("key".to_owned());
    episode.series_presentation_unique_key = Some("series-key".to_owned());
    episode.user_data_key = "tvdb-1234".to_owned();
    episode.overview = Some("Overview".to_owned());
    episode.tagline = Some("Tagline".to_owned());
    episode.aspect_ratio = Some("2.39:1".to_owned());
    episode.ratings.official_rating = Some("TV-14".to_owned());
    episode.ratings.community_rating = Some(8.5);
    episode.ratings.critic_rating = Some(91.0);
    episode.ratings.inherited_parental_rating_value = Some(14);
    episode.index_number = Some(1);
    episode.parent_index_number = Some(1);
    episode.run_time_ticks = Some(26_000_000_000);
    episode.dates.premiere_date = Some(at(10));
    episode.dates.production_year = Some(2015);
    episode.dates.date_last_refreshed = Some(at(20));
    episode.production_locations = vec!["Canada".to_owned()];
    episode.metadata.preferred_language = Some("en".to_owned());
    episode.metadata.locked_fields = vec![MetadataField::Name, MetadataField::Overview];
    episode.data = Some(serde_json::json!({"RemoteTrailers": []}));
    episode.episode = Some(EpisodeData {
        index_number_end: Some(2),
        ..EpisodeData::default()
    });
    episode.file = Some(FileData {
        size: Some(1_234_567),
        file_modified: Some(at(5)),
        container: Some("mkv".to_owned()),
        width: Some(1920),
        height: Some(1080),
        total_bitrate: Some(8_000_000),
        peak_bitrate: Some(14_000_000),
        has_subtitles: true,
        timestamp: Some(foxden_core::TransportStreamTimestamp::Valid),
        sidecar_files: vec![
            "/tv/E01.en.srt".to_owned(),
            "/tv/E01.odd\nname.ass".to_owned(),
        ],
        hidden_sidecars: vec!["/tv/E01.fr.srt".to_owned()],
    });
    items.save(&episode).await.unwrap();
    assert_eq!(items.get(episode.id).await.unwrap(), Some(episode.clone()));

    let mut series = series;
    series.series = Some(SeriesData {
        status: Some(SeriesStatus::Ended),
        air_days: vec!["Wednesday".to_owned()],
        air_time: Some("21:00".to_owned()),
        display_order: None,
    });
    items.save(&series).await.unwrap();
    assert_eq!(items.get(series.id).await.unwrap(), Some(series));

    let mut collection = item(
        ItemKind::BoxSet,
        "/data/collections/Heists [boxset]",
        "Heists",
    );
    collection.is_folder = true;
    collection.box_set = Some(BoxSetData {
        display_order: Some("SortName".to_owned()),
    });
    items.save(&collection).await.unwrap();
    assert_eq!(items.get(collection.id).await.unwrap(), Some(collection));

    let mut track = item(ItemKind::Audio, "/music/a/01.flac", "Track");
    track.audio = Some(AudioData {
        album: Some("Album".to_owned()),
        normalization_gain: Some(-2.5),
        has_lyrics: false,
    });
    track.extra_type = Some(ExtraType::ThemeSong);
    items.save(&track).await.unwrap();
    assert_eq!(items.get(track.id).await.unwrap(), Some(track));
}

#[foxden_test_database::test]
async fn saving_again_updates_and_drops_side_rows(pool: PgPool) {
    let db = database(pool).await;
    let items = db.items();
    let mut movie = item(
        ItemKind::Movie,
        "/movies/Heat (1995)/Heat (1995).mkv",
        "Heat",
    );
    movie.file = Some(FileData {
        size: Some(1),
        ..FileData::default()
    });
    items.save(&movie).await.unwrap();
    movie.names.name = "Heat (Director's Cut)".to_owned();
    movie.file = None;
    items.save(&movie).await.unwrap();
    let stored = items.get(movie.id).await.unwrap().unwrap();
    assert_eq!(stored.names.name, "Heat (Director's Cut)");
    assert_eq!(stored.file, None);
}

#[foxden_test_database::test]
async fn ancestors_are_ordered_and_replaced(pool: PgPool) {
    let db = database(pool).await;
    let items = db.items();
    let library = item(ItemKind::CollectionFolder, "/tv", "Shows");
    let series = item(ItemKind::Series, "/tv/S", "S");
    let season = item(ItemKind::Season, "/tv/S/Season 01", "Season 1");
    let episode = item(ItemKind::Episode, "/tv/S/Season 01/S01E01.mkv", "E");
    for each in [&library, &series, &season, &episode] {
        items.save(each).await.unwrap();
    }
    items
        .set_ancestors(episode.id, &[season.id, series.id, library.id])
        .await
        .unwrap();
    assert_eq!(
        items.ancestors(episode.id).await.unwrap(),
        [season.id, series.id, library.id]
    );
    items
        .set_ancestors(episode.id, &[library.id])
        .await
        .unwrap();
    assert_eq!(items.ancestors(episode.id).await.unwrap(), [library.id]);
    assert!(
        items
            .set_ancestors(episode.id, &[id(ItemKind::Folder, "/missing")])
            .await
            .is_err()
    );
}

#[foxden_test_database::test]
async fn delete_reports_whether_the_item_existed(pool: PgPool) {
    let db = database(pool).await;
    let items = db.items();
    let movie = item(ItemKind::Movie, "/movies/Heat.mkv", "Heat");
    items.save(&movie).await.unwrap();
    assert!(items.delete(movie.id).await.unwrap());
    assert!(!items.delete(movie.id).await.unwrap());
    assert_eq!(items.get(movie.id).await.unwrap(), None);
}

/// Two creations of one id at once: one saves, the other finds it taken;
/// a refused creation changes nothing.
#[foxden_test_database::test]
async fn creating_one_id_twice_at_once_saves_one(pool: PgPool) {
    let db = database(pool).await;
    let first = item(ItemKind::Playlist, "/p/Night", "Night");
    let mut second = first.clone();
    second.names.name = "Day".to_owned();
    let items = db.items();
    let (one, other) = tokio::join!(items.create(&first), items.create(&second));
    let mut created = [one.expect("creates"), other.expect("creates")];
    created.sort_unstable();
    assert_eq!(created, [false, true]);
    let stored = items.get(first.id).await.expect("reads").expect("stored");
    let mut later = first.clone();
    later.names.name = "Later".to_owned();
    assert!(!items.create(&later).await.expect("query"), "taken now");
    let kept = items.get(first.id).await.expect("reads").expect("stored");
    assert_eq!(kept.names.name, stored.names.name, "left as it was");
}

#[foxden_test_database::test]
async fn ids_under_a_path_are_the_folder_and_below_it(pool: PgPool) {
    let db = database(pool).await;
    let items = db.items();
    let inside = [
        item(ItemKind::Folder, "/media/a", "a"),
        item(ItemKind::Movie, "/media/a/x.mkv", "x"),
        item(ItemKind::Movie, "/media/a/deep/\u{e9}.mkv", "e"),
    ];
    // Next to it, sorting just before and after `/media/a/` byte by byte.
    let beside = [
        item(ItemKind::Movie, "/media/a.mkv", "dot"),
        item(ItemKind::Movie, "/media/ab.mkv", "ab"),
        item(ItemKind::Movie, "/media/a0/y.mkv", "zero"),
    ];
    for each in inside.iter().chain(&beside) {
        items.save(each).await.unwrap();
    }
    let mut found = items.ids_under_path("/media/a/").await.unwrap();
    found.sort();
    let mut expected: Vec<ItemId> = inside.iter().map(|each| each.id).collect();
    expected.sort();
    assert_eq!(found, expected);
}
