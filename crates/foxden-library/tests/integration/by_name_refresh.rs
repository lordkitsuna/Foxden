//! `refresh_by_name_items` against a database: items appear for the
//! names in use, a second run writes nothing, unused ones go.

use std::path::Path;

use chrono::Utc;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::ItemPerson;
use foxden_core::PathCase;
use foxden_core::PersonKind;
use foxden_db::Database;
use foxden_library::build::SortSettings;
use foxden_library::scan;
use foxden_library::scan::ByNameReport;
use foxden_library::scan::ByNameSettings;
use sqlx::PgPool;

const DATA: &str = "/data";

fn item(kind: ItemKind, path: &str, name: &str) -> Item {
    let id = ItemId::from_key(kind, path, DATA, PathCase::Sensitive).expect("has a type");
    let mut item = Item::new(id, kind, name);
    item.path = Some(path.to_owned());
    item
}

async fn refresh(db: &Database) -> ByNameReport {
    let sort = SortSettings::default();
    let settings = ByNameSettings {
        data_dir: Path::new(DATA),
        path_case: PathCase::Insensitive,
        sort: &sort,
        now: Utc::now(),
    };
    scan::refresh_by_name_items(db, &settings)
        .await
        .expect("refreshes")
}

async fn by_name(db: &Database) -> Vec<(String, String)> {
    let mut items: Vec<(String, String)> = db
        .items()
        .by_name_items()
        .await
        .expect("reads")
        .into_iter()
        .filter(|item| item.by_name)
        .map(|item| (item.kind.as_str().to_owned(), item.name))
        .collect();
    items.sort();
    items
}

#[foxden_test_database::test]
async fn by_name_items_follow_the_names_in_use(pool: PgPool) {
    let db = Database::from_pool(pool.clone()).await.expect("migrates");
    let mut heat = item(ItemKind::Movie, "/m/Heat.mkv", "Heat");
    heat.values.genres = vec!["Crime".to_owned()];
    heat.values.studios = vec!["Warner Bros.".to_owned(), "A24".to_owned()];
    heat.people = vec![ItemPerson {
        id: foxden_core::person_id("Al Pacino", Path::new(DATA), PathCase::Insensitive),
        name: "Al Pacino".to_owned(),
        kind: PersonKind::Actor,
        role: None,
        sort_order: None,
        image_url: None,
    }];
    let can = item(ItemKind::MusicArtist, "/music/Can", "Can");
    let mut song = item(ItemKind::Audio, "/music/Can/a.flac", "Mushroom");
    song.values.genres = vec!["Krautrock".to_owned()];
    song.values.artists = vec!["Can".to_owned(), "Damo Suzuki".to_owned()];
    // A library artist: a folder with a parent.
    let library = item(ItemKind::CollectionFolder, "/root/Music", "Music");
    let mut can = can;
    can.links.parent_id = Some(library.id);
    song.links.parent_id = Some(can.id);
    db.items()
        .save_many(&[library, can, heat.clone(), song])
        .await
        .expect("saves");
    let report = refresh(&db).await;
    assert_eq!(report.created, 6);
    assert_eq!(
        by_name(&db).await,
        [
            ("Genre".to_owned(), "Crime".to_owned()),
            ("MusicArtist".to_owned(), "Damo Suzuki".to_owned()),
            ("MusicGenre".to_owned(), "Krautrock".to_owned()),
            ("Person".to_owned(), "Al Pacino".to_owned()),
            ("Studio".to_owned(), "A24".to_owned()),
            ("Studio".to_owned(), "Warner Bros.".to_owned()),
        ],
        "Can has a library folder"
    );
    let crime = foxden_core::genre_id("Crime", Path::new(DATA), PathCase::Insensitive);
    let stored = db
        .items()
        .get(crime)
        .await
        .expect("reads")
        .expect("the genre");
    assert_eq!(stored.names.sort_name, "crime");

    let xmin = |pool: PgPool| async move {
        sqlx::query_scalar::<_, String>("SELECT string_agg(xmin::text, ',' ORDER BY id) FROM items")
            .fetch_one(&pool)
            .await
            .expect("xmin")
    };
    let before = xmin(pool.clone()).await;
    assert_eq!(refresh(&db).await, ByNameReport::default(), "nothing new");
    assert_eq!(xmin(pool.clone()).await, before, "no row rewritten");

    heat.values.genres.clear();
    db.items().save(&heat).await.expect("saves");
    let studio = foxden_core::studio_id("Warner Bros.", Path::new(DATA), PathCase::Insensitive);
    sqlx::query("UPDATE items SET is_locked = true WHERE id = $1")
        .bind(studio.as_uuid())
        .execute(&pool)
        .await
        .expect("locks");
    heat.values.studios.clear();
    db.items().save(&heat).await.expect("saves");
    let report = refresh(&db).await;
    assert_eq!(
        report.removed, 2,
        "the genre and A24 (its value is no longer linked); the locked studio stays"
    );
    let names = by_name(&db).await;
    assert!(
        !names.contains(&("Genre".to_owned(), "Crime".to_owned())),
        "unused genre removed: {names:?}"
    );
    assert!(
        names.contains(&("Studio".to_owned(), "Warner Bros.".to_owned())),
        "locked items stay"
    );
}

#[foxden_test_database::test]
async fn people_take_photos_from_their_credits(pool: PgPool) {
    let db = Database::from_pool(pool.clone()).await.expect("migrates");
    let credit = |name: &str, url: Option<&str>| ItemPerson {
        id: foxden_core::person_id(name, Path::new(DATA), PathCase::Insensitive),
        name: name.to_owned(),
        kind: PersonKind::Actor,
        role: None,
        sort_order: None,
        image_url: url.map(str::to_owned),
    };
    let mut heat = item(ItemKind::Movie, "/m/Heat.mkv", "Heat");
    heat.people = vec![
        credit("Al Pacino", Some(" https://img/pacino.jpg ")),
        credit("Val Kilmer", None),
        credit("Amy Brenneman", Some("  ")),
    ];
    let mut ronin = item(ItemKind::Movie, "/m/Ronin.mkv", "Ronin");
    ronin.people = vec![credit("Val Kilmer", Some("https://img/kilmer.jpg"))];
    db.items().save_many(&[heat, ronin]).await.expect("saves");
    let report = refresh(&db).await;
    assert_eq!(report.person_photos, 2);
    let photo = |name: &str| {
        let db = db.clone();
        let id = foxden_core::person_id(name, Path::new(DATA), PathCase::Insensitive);
        async move {
            let person = db.items().get(id).await.expect("reads").expect("a person");
            person
                .images
                .iter()
                .map(|image| (image.kind, image.source, image.path.clone()))
                .collect::<Vec<_>>()
        }
    };
    assert_eq!(
        photo("Al Pacino").await,
        [(
            foxden_core::ImageType::Primary,
            foxden_core::ImageSource::Nfo,
            "https://img/pacino.jpg".to_owned()
        )]
    );
    assert_eq!(
        photo("Val Kilmer").await[0].2,
        "https://img/kilmer.jpg",
        "any credit's"
    );
    assert!(
        photo("Amy Brenneman").await.is_empty(),
        "blank URLs count as none"
    );
    assert_eq!(refresh(&db).await.person_photos, 0, "set once");
}

/// How long the refresh takes on a large library (40,000 movies, 30,000
/// people with 10 credits a movie, 40 genres, 2,000 studios): the first
/// run, which creates every item, and the next, which finds all of them.
/// Ignored by default; run with `cargo test -p foxden-library --test
/// integration by_name_refresh::timing -- --ignored --nocapture`.
#[foxden_test_database::test]
#[ignore = "a timing, not a check"]
async fn timing_on_a_large_library(pool: PgPool) {
    let db = Database::from_pool(pool.clone()).await.expect("migrates");
    let mut movies = Vec::new();
    for number in 0..40_000 {
        let mut movie = item(
            ItemKind::Movie,
            &format!("/m/Film {number}.mkv"),
            &format!("Film {number}"),
        );
        movie.values.genres = vec![format!("Genre {}", number % 40)];
        movie.values.studios = vec![format!("Studio {}", number % 2000)];
        movies.push(movie);
    }
    for chunk in movies.chunks(1000) {
        db.items().save_many(chunk).await.expect("saves");
    }
    sqlx::query(
        "INSERT INTO people (id, name)
         SELECT md5('person ' || n)::uuid, 'Person ' || n FROM generate_series(0, 29999) n",
    )
    .execute(&pool)
    .await
    .expect("people");
    sqlx::query(
        "INSERT INTO item_people (item_id, person_id, kind, list_order)
         SELECT i.id, md5('person ' || ((row_number() OVER (ORDER BY i.id) * 7 + k) % 30000))::uuid,
                'Actor', k
         FROM items i CROSS JOIN generate_series(0, 9) k WHERE i.kind = 'Movie'",
    )
    .execute(&pool)
    .await
    .expect("credits");
    sqlx::query("ANALYZE")
        .execute(&pool)
        .await
        .expect("analyzes");
    for run in ["first", "again"] {
        let started = std::time::Instant::now();
        let report = refresh(&db).await;
        println!("{run}: {:?} {report:?}", started.elapsed());
    }
    // The scan's other passes, as the coordinator runs them after.
    let data = tempfile::tempdir().expect("data folder");
    let sort = SortSettings::default();
    let collections = foxden_library::RowLibrarySettings {
        data_dir: data.path(),
        path_case: PathCase::Sensitive,
        sort: &sort,
        now: Utc::now(),
    };
    let started = std::time::Instant::now();
    scan::link_playlist_files(&db).await.expect("links");
    let linked = started.elapsed();
    scan::gather_collections(&db, &collections, "US")
        .await
        .expect("gathers");
    let gathered = started.elapsed();
    scan::refresh_linked_folders(&db, "US")
        .await
        .expect("refreshes");
    let refreshed = started.elapsed();
    scan::refresh_dynamic_images(&db, data.path())
        .await
        .expect("images");
    println!(
        "playlists {linked:?}, collections {gathered:?}, linked folders {refreshed:?}, \
         images {:?} (cumulative)",
        started.elapsed()
    );
}
