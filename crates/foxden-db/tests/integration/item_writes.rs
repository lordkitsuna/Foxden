//! The scan write path: batch saves, unchanged saves write nothing, and
//! ancestor rows change incrementally (subtree moves included).

use chrono::DateTime;
use chrono::TimeZone;
use chrono::Utc;
use foxden_core::AudioData;
use foxden_core::EpisodeData;
use foxden_core::FileData;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::PathCase;
use foxden_core::SeriesData;
use foxden_core::SeriesStatus;
use foxden_db::Database;
use foxden_db::ItemAncestors;
use sqlx::PgPool;

fn at(seconds: i64) -> DateTime<Utc> {
    Utc.timestamp_opt(1_700_000_000 + seconds, 0)
        .single()
        .expect("a valid timestamp")
}

fn item(kind: ItemKind, path: &str) -> Item {
    let id = ItemId::from_key(kind, path, "/config", PathCase::Sensitive)
        .expect("test kinds have a .NET type");
    let name = path.rsplit('/').next().unwrap_or(path);
    let mut item = Item::new(id, kind, name);
    item.path = Some(path.to_owned());
    item.dates.date_created = at(0);
    item.dates.date_modified = at(1);
    item
}

/// A small TV and music library, children before parents so the batch
/// relies on links being checked at the end of the statement.
struct Library {
    shows: Item,
    music: Item,
    series: Item,
    season: Item,
    episodes: Vec<Item>,
    track: Item,
}

impl Library {
    fn new() -> Self {
        let shows = item(ItemKind::CollectionFolder, "/tv");
        let music = item(ItemKind::CollectionFolder, "/music");
        let mut series = item(ItemKind::Series, "/tv/The Expanse");
        series.links.parent_id = Some(shows.id);
        series.series = Some(SeriesData {
            status: Some(SeriesStatus::Ended),
            air_days: vec!["Wednesday".to_owned()],
            ..SeriesData::default()
        });
        series.production_locations = vec!["Canada".to_owned()];
        let mut season = item(ItemKind::Season, "/tv/The Expanse/Season 01");
        season.links.parent_id = Some(series.id);
        let mut episodes = Vec::new();
        for number in 1..=2 {
            let path = format!("/tv/The Expanse/Season 01/S01E0{number}.mkv");
            let mut episode = item(ItemKind::Episode, &path);
            episode.links.parent_id = Some(season.id);
            episode.links.series_id = Some(series.id);
            episode.index_number = Some(number);
            episode.episode = Some(EpisodeData::default());
            episode.file = Some(FileData {
                size: Some(1000),
                file_modified: Some(at(5)),
                ..FileData::default()
            });
            episode.data = Some(serde_json::json!({"RemoteTrailers": []}));
            episodes.push(episode);
        }
        let mut track = item(ItemKind::Audio, "/music/A/01.flac");
        track.links.parent_id = Some(music.id);
        track.ratings.community_rating = Some(7.3);
        track.audio = Some(AudioData {
            album: Some("Album".to_owned()),
            normalization_gain: None,
            has_lyrics: false,
        });
        Self {
            shows,
            music,
            series,
            season,
            episodes,
            track,
        }
    }

    /// Episodes 1 and 2, season, series, track, then the two libraries.
    fn items(&self) -> Vec<Item> {
        let mut items = self.episodes.clone();
        for each in [
            &self.season,
            &self.series,
            &self.track,
            &self.shows,
            &self.music,
        ] {
            items.push(each.clone());
        }
        items
    }

    fn ancestors(&self) -> Vec<ItemAncestors> {
        let mut batch = vec![
            ItemAncestors {
                item: self.series.id,
                ancestors: vec![self.shows.id],
            },
            ItemAncestors {
                item: self.season.id,
                ancestors: vec![self.series.id, self.shows.id],
            },
            ItemAncestors {
                item: self.track.id,
                ancestors: vec![self.music.id],
            },
        ];
        for episode in &self.episodes {
            batch.push(ItemAncestors {
                item: episode.id,
                ancestors: vec![self.season.id, self.series.id, self.shows.id],
            });
        }
        batch
    }
}

/// Every stored row with its row version (`xmin`), which changes whenever
/// the row is rewritten, even with the same values.
async fn row_versions(pool: &PgPool) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT name || ' ' || version FROM (
             SELECT 'items ' || id AS name, xmin::text AS version FROM items
             UNION ALL SELECT 'episodes ' || item_id, xmin::text FROM episodes
             UNION ALL SELECT 'series ' || item_id, xmin::text FROM series
             UNION ALL SELECT 'audio ' || item_id, xmin::text FROM audio_items
             UNION ALL SELECT 'files ' || item_id, xmin::text FROM item_files
             UNION ALL SELECT 'ancestor ' || item_id || ' ' || ancestor_id, xmin::text
                 FROM item_ancestors
         ) AS versions ORDER BY 1",
    )
    .fetch_all(pool)
    .await
    .expect("row versions")
}

async fn saved_library(pool: &PgPool) -> (Database, Library) {
    let db = Database::from_pool(pool.clone())
        .await
        .expect("migrations apply to the test database");
    let library = Library::new();
    let written = db
        .items()
        .save_many(&library.items())
        .await
        .expect("the library saves");
    assert_eq!(
        written,
        7 + 2 + 1 + 1 + 2,
        "items, episodes, series, audio, files"
    );
    let written = db
        .items()
        .save_ancestors(&library.ancestors())
        .await
        .expect("the ancestors save");
    assert_eq!(written, 1 + 2 + 1 + 3 + 3, "one row per ancestor");
    (db, library)
}

#[foxden_test_database::test]
async fn an_unchanged_rescan_writes_no_rows(pool: PgPool) {
    let (db, library) = saved_library(&pool).await;
    let before = row_versions(&pool).await;
    let items = db.items();
    assert_eq!(items.save_many(&library.items()).await.unwrap(), 0, "items");
    assert_eq!(
        items.save_ancestors(&library.ancestors()).await.unwrap(),
        0,
        "ancestors"
    );
    assert_eq!(
        items
            .set_ancestors(library.series.id, &[library.shows.id])
            .await
            .unwrap(),
        0,
        "subtree"
    );
    assert_eq!(row_versions(&pool).await, before, "no row was rewritten");
    let stored = items.get(library.episodes[0].id).await.unwrap();
    assert_eq!(stored.as_ref(), Some(&library.episodes[0]), "round trip");
}

#[foxden_test_database::test]
async fn unchanged_ancestor_rows_are_not_locked(pool: PgPool) {
    let (db, library) = saved_library(&pool).await;
    // `ON CONFLICT DO UPDATE ... WHERE` would lock these rows, its `WHERE`
    // false or not, and wait for this share lock.
    let mut locks = pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM item_ancestors FOR SHARE")
        .execute(&mut *locks)
        .await
        .unwrap();
    let items = db.items();
    let saves = async {
        let saved = items.save_ancestors(&library.ancestors()).await.unwrap();
        let moved = items
            .set_ancestors(library.series.id, &[library.shows.id])
            .await
            .unwrap();
        (saved, moved)
    };
    let written = tokio::time::timeout(std::time::Duration::from_secs(30), saves).await;
    locks.rollback().await.unwrap();
    assert_eq!(
        written.expect("the saves waited for no row lock"),
        (0, 0),
        "nothing written"
    );
}

#[foxden_test_database::test]
async fn a_change_rewrites_only_the_changed_rows(pool: PgPool) {
    let (db, library) = saved_library(&pool).await;
    let before = row_versions(&pool).await;
    let mut items = library.items();
    items[0].names.name = "Dulcinea".to_owned();
    items[1].file.as_mut().expect("episode file").size = Some(2000);
    items[3]
        .series
        .as_mut()
        .expect("series data")
        .air_days
        .clear();
    items[4].audio = None;
    assert_eq!(db.items().save_many(&items).await.unwrap(), 4, "four rows");
    let after = row_versions(&pool).await;
    let changed: Vec<&String> = after.iter().filter(|row| !before.contains(row)).collect();
    assert_eq!(
        changed.len(),
        3,
        "audio row deleted, three rewritten: {changed:?}"
    );
    assert_eq!(after.len(), before.len() - 1, "one row fewer");
    let stored = db.items().get(items[3].id).await.unwrap();
    assert_eq!(stored.as_ref(), Some(&items[3]), "series round trip");
}

#[foxden_test_database::test]
async fn ancestor_lists_change_incrementally(pool: PgPool) {
    let (db, library) = saved_library(&pool).await;
    let items = db.items();
    let episode = library.episodes[0].id;
    let mut batch = vec![ItemAncestors {
        item: episode,
        ancestors: vec![library.series.id, library.season.id, library.shows.id],
    }];
    assert_eq!(
        items.save_ancestors(&batch).await.unwrap(),
        2,
        "two depths swap"
    );
    batch[0].ancestors = vec![library.shows.id];
    assert_eq!(
        items.save_ancestors(&batch).await.unwrap(),
        3,
        "two rows removed, one depth changed"
    );
    assert_eq!(
        items.ancestors(episode).await.unwrap(),
        [library.shows.id],
        "kept"
    );
}

#[foxden_test_database::test]
async fn moving_a_folder_moves_its_subtree(pool: PgPool) {
    let (db, library) = saved_library(&pool).await;
    let items = db.items();
    let written = items
        .set_ancestors(library.series.id, &[library.music.id])
        .await
        .unwrap();
    assert_eq!(
        written, 8,
        "the series, its season and two episodes each swap the library row"
    );
    assert_eq!(
        items.ancestors(library.series.id).await.unwrap(),
        [library.music.id],
        "series"
    );
    assert_eq!(
        items.ancestors(library.season.id).await.unwrap(),
        [library.series.id, library.music.id],
        "season"
    );
    for episode in &library.episodes {
        assert_eq!(
            items.ancestors(episode.id).await.unwrap(),
            [library.season.id, library.series.id, library.music.id],
            "episode"
        );
    }
    assert_eq!(
        items
            .set_ancestors(library.series.id, &[library.music.id])
            .await
            .unwrap(),
        0,
        "a repeated move writes nothing"
    );
}

#[foxden_test_database::test]
async fn images_save_in_order_and_rewrite_only_changes(pool: PgPool) {
    use foxden_core::ImageType;
    use foxden_core::ItemImage;

    let database = Database::from_pool(pool.clone()).await.expect("migrates");
    let mut movie = item(ItemKind::Movie, "/movies/Heat.mkv");
    movie.images = vec![
        ItemImage::new(
            ImageType::Primary,
            "/movies/Heat-poster.jpg".to_owned(),
            Some(at(1)),
        ),
        ItemImage::new(
            ImageType::Backdrop,
            "/movies/Heat-fanart.jpg".to_owned(),
            Some(at(2)),
        ),
        ItemImage::new(
            ImageType::Backdrop,
            "/movies/Heat-fanart1.jpg".to_owned(),
            None,
        ),
    ];
    movie.images[0].width = 1000;
    movie.images[0].blurhash = Some("LEHV6n".to_owned());
    movie.images[0].source = foxden_core::ImageSource::Nfo;
    let items = database.items();
    items
        .save_many(std::slice::from_ref(&movie))
        .await
        .expect("saves");
    let stored = items.get(movie.id).await.expect("reads").expect("stored");
    let order: Vec<&str> = stored
        .images
        .iter()
        .map(|image| image.path.as_str())
        .collect();
    assert_eq!(
        order,
        [
            "/movies/Heat-fanart.jpg",
            "/movies/Heat-fanart1.jpg",
            "/movies/Heat-poster.jpg"
        ],
        "backdrops in order"
    );
    let poster = stored
        .images
        .iter()
        .find(|image| image.kind == ImageType::Primary);
    assert_eq!(poster, Some(&movie.images[0]), "every field");
    assert_eq!(
        items
            .save_many(std::slice::from_ref(&movie))
            .await
            .expect("saves"),
        0
    );
    movie.images.truncate(2);
    movie.images[1].path = "/movies/Heat-background.jpg".to_owned();
    assert_eq!(
        items
            .save_many(std::slice::from_ref(&movie))
            .await
            .expect("saves"),
        2,
        "one changed, one removed"
    );
    let stored = items.get(movie.id).await.expect("reads").expect("stored");
    assert_eq!(stored.images.len(), 2);
    assert!(
        stored
            .images
            .iter()
            .any(|image| image.path == "/movies/Heat-background.jpg")
    );
    movie.images[0].source = foxden_core::ImageSource::Embedded;
    assert_eq!(
        items
            .save_many(std::slice::from_ref(&movie))
            .await
            .expect("saves"),
        1,
        "a changed source"
    );
    let stored = items.get(movie.id).await.expect("reads").expect("stored");
    assert!(
        stored
            .images
            .iter()
            .any(|image| image.source == foxden_core::ImageSource::Embedded)
    );
}
