//! `ItemRepository::query`: filters, recursion, sorting, paging, user data.

use chrono::DateTime;
use chrono::TimeZone;
use chrono::Utc;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::PathCase;
use foxden_db::Database;
use foxden_db::ItemQuery;
use foxden_db::ItemSortField;
use foxden_db::ParentFilter;
use foxden_db::SortDirection;
use foxden_db::SortSpec;
use foxden_db::TotalCount;
use foxden_db::ValueFilters;
use sqlx::PgPool;
use uuid::Uuid;

fn at(days: i64) -> DateTime<Utc> {
    Utc.timestamp_opt(1_600_000_000 + days * 86_400, 0)
        .single()
        .expect("a valid timestamp")
}

fn new_item(kind: ItemKind, path: &str, name: &str, parent: Option<&Item>) -> Item {
    let id = ItemId::from_key(kind, path, "/config", PathCase::Sensitive).expect("kind has a type");
    let mut item = Item::new(id, kind, name);
    item.path = Some(path.to_owned());
    item.names.sort_name = name.to_lowercase();
    item.links.parent_id = parent.map(|parent| parent.id);
    item.dates.date_created = at(0);
    item.dates.date_modified = at(0);
    item.is_folder = matches!(
        kind,
        ItemKind::CollectionFolder | ItemKind::Series | ItemKind::Season
    );
    item
}

/// Library "Mixed": movies Heat (1995, Crime), Alien (1979, Horror/Sci-Fi),
/// 100% Wolf (no year); series The Expanse → Season 1 → two episodes.
struct Library {
    db: Database,
    library: Item,
    heat: Item,
    alien: Item,
    wolf: Item,
    series: Item,
    episodes: [Item; 2],
    user: Uuid,
}

async fn library(pool: PgPool) -> Library {
    let db = Database::from_pool(pool.clone()).await.expect("migrates");
    let library = new_item(ItemKind::CollectionFolder, "/media", "Mixed", None);
    let heat = movie("Heat", Some(1995), 3, &library);
    let alien = movie("Alien", Some(1979), 2, &library);
    let wolf = movie("100% Wolf", None, 0, &library);
    let series = new_item(
        ItemKind::Series,
        "/media/The Expanse",
        "The Expanse",
        Some(&library),
    );
    let season = new_item(
        ItemKind::Season,
        "/media/The Expanse/Season 01",
        "Season 1",
        Some(&series),
    );
    let mut episodes = episodes(&series, &season);
    episodes[1].dates.date_created = at(5);
    let tree = [
        &library,
        &heat,
        &alien,
        &wolf,
        &series,
        &season,
        &episodes[0],
        &episodes[1],
    ];
    save_tree(&db, tree).await;
    let genres = [
        (&heat, "Crime"),
        (&alien, "Horror"),
        (&alien, "Science Fiction"),
    ];
    add_genres(&pool, &genres).await;
    let user = add_user_data(&pool, &heat, &alien).await;

    Library {
        db,
        library,
        heat,
        alien,
        wolf,
        series,
        episodes,
        user,
    }
}

/// A movie in `library`, created `created_day` days into the fixture.
fn movie(name: &str, year: Option<i32>, created_day: i64, library: &Item) -> Item {
    let path = format!("/media/{name}.mkv");
    let mut movie = new_item(ItemKind::Movie, &path, name, Some(library));
    movie.dates.production_year = year;
    movie.dates.date_created = at(created_day);
    movie
}

/// Episodes 1 and 2 of season 1 of `series`.
fn episodes(series: &Item, season: &Item) -> [Item; 2] {
    [1, 2].map(|number| {
        let mut episode = new_item(
            ItemKind::Episode,
            &format!("/media/The Expanse/Season 01/S01E0{number}.mkv"),
            &format!("Episode {number}"),
            Some(season),
        );
        episode.links.series_id = Some(series.id);
        episode.index_number = Some(number);
        episode.parent_index_number = Some(1);
        episode
    })
}

/// Saves `[library, heat, alien, wolf, series, season, episode 1, episode 2]`
/// and their ancestor rows.
async fn save_tree(db: &Database, tree: [&Item; 8]) {
    let items = db.items();
    for item in tree {
        items.save(item).await.expect("saves");
    }
    let [library, heat, alien, wolf, series, season, first, second] = tree;
    for top in [heat, alien, wolf, series] {
        items
            .set_ancestors(top.id, &[library.id])
            .await
            .expect("ancestors");
    }
    let season_ancestors = [series.id, library.id];
    items
        .set_ancestors(season.id, &season_ancestors)
        .await
        .expect("ancestors");
    for episode in [first, second] {
        items
            .set_ancestors(episode.id, &[season.id, series.id, library.id])
            .await
            .expect("ancestors");
    }
}

async fn add_genres(pool: &PgPool, genres: &[(&Item, &str)]) {
    for (item, genre) in genres {
        sqlx::query(
            "WITH v AS (INSERT INTO item_values (kind, value, clean_value) VALUES ('Genre', $2, lower($2))
                        ON CONFLICT (kind, value) DO UPDATE SET value = EXCLUDED.value RETURNING id)
             INSERT INTO item_value_links (item_id, value_id) SELECT $1, id FROM v",
        )
        .bind(item.id.as_uuid())
        .bind(genre)
        .execute(pool)
        .await
        .expect("genre");
    }
}

/// A user who played Heat on day 10 (favourite) and is half-way through
/// Alien since day 20.
async fn add_user_data(pool: &PgPool, heat: &Item, alien: &Item) -> Uuid {
    let user = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, username, authentication_provider_id, password_reset_provider_id)
         VALUES ($1, 'erin', 'Default', 'Default')",
    )
    .bind(user)
    .execute(pool)
    .await
    .expect("user");
    sqlx::query(
        "INSERT INTO user_data (user_id, data_key, played, play_count, last_played_date, is_favorite, playback_position_ticks)
         VALUES ($1, $2, true, 1, $3, true, 0), ($1, $4, false, 0, $5, false, 600000000)",
    )
    .bind(user)
    .bind(&heat.user_data_key)
    .bind(at(10))
    .bind(&alien.user_data_key)
    .bind(at(20))
    .execute(pool)
    .await
    .expect("user data");
    user
}

async fn names(lib: &Library, query: &ItemQuery) -> Vec<String> {
    let page = lib.db.items().query(query).await.expect("query runs");
    page.items.into_iter().map(|item| item.names.name).collect()
}

fn sorted_by(field: ItemSortField, direction: SortDirection) -> Vec<SortSpec> {
    vec![SortSpec { field, direction }]
}

#[foxden_test_database::test]
async fn children_versus_descendants(pool: PgPool) {
    let lib = library(pool).await;
    let children = ItemQuery {
        parent: Some(ParentFilter::Children(lib.library.id)),
        ..ItemQuery::default()
    };
    assert_eq!(
        names(&lib, &children).await,
        ["100% Wolf", "Alien", "Heat", "The Expanse"]
    );
    let episodes = ItemQuery {
        parent: Some(ParentFilter::Descendants(lib.library.id)),
        include_kinds: vec![ItemKind::Episode],
        ..ItemQuery::default()
    };
    assert_eq!(names(&lib, &episodes).await, ["Episode 1", "Episode 2"]);
    let not_folders = ItemQuery {
        parent: Some(ParentFilter::Descendants(lib.library.id)),
        is_folder: Some(false),
        exclude_kinds: vec![ItemKind::Episode],
        ..ItemQuery::default()
    };
    assert_eq!(
        names(&lib, &not_folders).await,
        ["100% Wolf", "Alien", "Heat"]
    );
    let under_series = ItemQuery {
        ancestor_ids: vec![lib.heat.id, lib.series.id],
        is_folder: Some(false),
        ..ItemQuery::default()
    };
    assert_eq!(names(&lib, &under_series).await, ["Episode 1", "Episode 2"]);
}

#[foxden_test_database::test]
async fn a_library_s_descendants_by_its_items_library(pool: PgPool) {
    let lib = library(pool.clone()).await;
    let queries = [
        ItemQuery {
            parent: Some(ParentFilter::Descendants(lib.library.id)),
            ..ItemQuery::default()
        },
        ItemQuery {
            ancestor_ids: vec![lib.library.id],
            ..ItemQuery::default()
        },
    ];
    let mut through_ancestors = Vec::new();
    for query in &queries {
        through_ancestors.push(names(&lib, query).await);
    }
    // As a scan stores them: the library's items carry it as their top
    // parent, the library itself too, and it has a `libraries` row.
    sqlx::query("UPDATE items SET top_parent_id = $1")
        .bind(lib.library.id.as_uuid())
        .execute(&pool)
        .await
        .expect("updates");
    let row = foxden_core::Library {
        id: lib.library.id,
        name: "Mixed".to_owned(),
        library_type: None,
        options: foxden_core::LibraryOptions::default(),
    };
    assert!(lib.db.libraries().insert(&row).await.expect("inserts"));
    for (query, expected) in queries.iter().zip(&through_ancestors) {
        let found = names(&lib, query).await;
        assert_eq!(&found, expected, "the same items either way");
        assert!(
            !found.contains(&"Mixed".to_owned()),
            "not the library itself"
        );
    }
    assert_eq!(
        through_ancestors[0].len(),
        7,
        "every item below the library"
    );
    // Latest's shape under one library: newest first, one page.
    let latest = ItemQuery {
        ancestor_ids: vec![lib.library.id],
        is_folder: Some(false),
        sort: sorted_by(ItemSortField::DateCreated, SortDirection::Descending),
        limit: Some(2),
        total_count: TotalCount::Skip,
        ..ItemQuery::default()
    };
    assert_eq!(names(&lib, &latest).await, ["Episode 2", "Heat"]);
}

#[foxden_test_database::test]
async fn paging_reports_the_total(pool: PgPool) {
    let lib = library(pool).await;
    let mut query = ItemQuery {
        include_kinds: vec![ItemKind::Movie],
        start_index: 1,
        limit: Some(1),
        ..ItemQuery::default()
    };
    let page = lib.db.items().query(&query).await.unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].id, lib.alien.id);
    assert_eq!(page.total_record_count, Some(3));
    query.start_index = 10;
    let page = lib.db.items().query(&query).await.unwrap();
    assert!(page.items.is_empty());
    assert_eq!(page.total_record_count, Some(3), "total past the last page");
    query.start_index = 0;
    query.limit = Some(0);
    let page = lib.db.items().query(&query).await.unwrap();
    assert!(page.items.is_empty());
    assert_eq!(
        page.total_record_count,
        Some(3),
        "limit 0 asks for the count"
    );
    query.total_count = TotalCount::Skip;
    assert_eq!(
        lib.db
            .items()
            .query(&query)
            .await
            .unwrap()
            .total_record_count,
        None
    );
    query.start_index = 1;
    query.limit = Some(1);
    let page = lib.db.items().query(&query).await.unwrap();
    let ids: Vec<_> = page.items.iter().map(|item| item.id).collect();
    assert_eq!(ids, [lib.alien.id], "the same page, uncounted");
    assert_eq!(page.total_record_count, None);
}

#[foxden_test_database::test]
async fn sorting_puts_nulls_first_ascending(pool: PgPool) {
    let lib = library(pool).await;
    let mut query = ItemQuery {
        include_kinds: vec![ItemKind::Movie],
        sort: sorted_by(ItemSortField::ProductionYear, SortDirection::Ascending),
        ..ItemQuery::default()
    };
    assert_eq!(names(&lib, &query).await, ["100% Wolf", "Alien", "Heat"]);
    query.sort = sorted_by(ItemSortField::ProductionYear, SortDirection::Descending);
    assert_eq!(names(&lib, &query).await, ["Heat", "Alien", "100% Wolf"]);
    query.sort = sorted_by(ItemSortField::DateCreated, SortDirection::Descending);
    assert_eq!(names(&lib, &query).await, ["Heat", "Alien", "100% Wolf"]);
}

#[foxden_test_database::test]
async fn user_data_filters_and_sorts(pool: PgPool) {
    let lib = library(pool).await;
    let movies = |query: ItemQuery| ItemQuery {
        user_id: Some(lib.user),
        include_kinds: vec![ItemKind::Movie],
        ..query
    };
    let played = movies(ItemQuery {
        is_played: Some(true),
        ..ItemQuery::default()
    });
    assert_eq!(names(&lib, &played).await, ["Heat"]);
    let unplayed = movies(ItemQuery {
        is_played: Some(false),
        ..ItemQuery::default()
    });
    assert_eq!(names(&lib, &unplayed).await, ["100% Wolf", "Alien"]);
    let favorites = movies(ItemQuery {
        is_favorite: Some(true),
        ..ItemQuery::default()
    });
    assert_eq!(names(&lib, &favorites).await, ["Heat"]);
    let resumable = movies(ItemQuery {
        is_resumable: Some(true),
        ..ItemQuery::default()
    });
    assert_eq!(names(&lib, &resumable).await, ["Alien"]);
    let recently_played = movies(ItemQuery {
        sort: sorted_by(ItemSortField::DatePlayed, SortDirection::Descending),
        ..ItemQuery::default()
    });
    assert_eq!(
        names(&lib, &recently_played).await,
        ["Alien", "Heat", "100% Wolf"]
    );
    // Without a user, per-user filters do not apply.
    let no_user = ItemQuery {
        user_id: None,
        ..played
    };
    assert_eq!(names(&lib, &no_user).await.len(), 3);
}

#[foxden_test_database::test]
async fn genres_years_and_text(pool: PgPool) {
    let lib = library(pool).await;
    let horror = ItemQuery {
        values: ValueFilters {
            genres: vec!["horror".to_owned()],
            ..ValueFilters::default()
        },
        ..ItemQuery::default()
    };
    assert_eq!(names(&lib, &horror).await, ["Alien"]);
    let nineties = ItemQuery {
        years: vec![1995, 1996],
        ..ItemQuery::default()
    };
    assert_eq!(names(&lib, &nineties).await, ["Heat"]);
    let search = |term: &str| ItemQuery {
        search_term: Some(term.to_owned()),
        ..ItemQuery::default()
    };
    // Series names are not searched (Jellyfin matches the item's own name).
    assert_eq!(names(&lib, &search("expanse")).await, ["The Expanse"]);
    // Ranked: exact, prefix + space, prefix, contains; then sort name.
    assert_eq!(
        names(&lib, &search("a")).await,
        ["Alien", "Heat", "Season 1", "The Expanse"]
    );
    assert_eq!(names(&lib, &search("LIE")).await, ["Alien"]);
    // `_` is a LIKE wildcard in Jellyfin's search.
    assert_eq!(names(&lib, &search("h_at")).await, ["Heat"]);
    // Diacritics are ignored on both sides.
    let mut amelie = movie("Amélie", Some(2001), 1, &lib.library);
    amelie.names.original_title = Some("Le Fabuleux Destin d'Amélie Poulain".to_owned());
    lib.db.items().save(&amelie).await.unwrap();
    assert_eq!(names(&lib, &search("amelie")).await, ["Amélie"]);
    assert_eq!(names(&lib, &search("fabuleux")).await, ["Amélie"]);
    // `%` is literal, not a wildcard.
    let percent = ItemQuery {
        name_starts_with: Some("100%".to_owned()),
        ..ItemQuery::default()
    };
    assert_eq!(names(&lib, &percent).await, ["100% Wolf"]);
    let wildcard = ItemQuery {
        name_starts_with: Some("%".to_owned()),
        ..ItemQuery::default()
    };
    assert!(names(&lib, &wildcard).await.is_empty());
}

#[foxden_test_database::test]
async fn ids_series_and_episode_numbers(pool: PgPool) {
    let lib = library(pool).await;
    let by_ids = ItemQuery {
        ids: vec![lib.heat.id, lib.wolf.id],
        exclude_ids: vec![lib.wolf.id],
        ..ItemQuery::default()
    };
    assert_eq!(names(&lib, &by_ids).await, ["Heat"]);
    let second = ItemQuery {
        series_id: Some(lib.series.id),
        parent_index_number: Some(1),
        index_number: Some(2),
        ..ItemQuery::default()
    };
    let page = lib.db.items().query(&second).await.unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].id, lib.episodes[1].id);
    // Next Up's episodes of several series (Heat is none).
    let of_series = ItemQuery {
        series_ids: vec![lib.series.id, lib.heat.id],
        ..ItemQuery::default()
    };
    assert_eq!(names(&lib, &of_series).await, ["Episode 1", "Episode 2"]);
    let of_one = ItemQuery {
        series_ids: vec![lib.series.id],
        index_number: Some(2),
        ..ItemQuery::default()
    };
    assert_eq!(names(&lib, &of_one).await, ["Episode 2"]);
    let by_series = ItemQuery {
        include_kinds: vec![ItemKind::Episode],
        sort: vec![
            SortSpec {
                field: ItemSortField::SeriesSortName,
                direction: SortDirection::Ascending,
            },
            SortSpec {
                field: ItemSortField::IndexNumber,
                direction: SortDirection::Descending,
            },
        ],
        ..ItemQuery::default()
    };
    assert_eq!(names(&lib, &by_series).await, ["Episode 2", "Episode 1"]);
}
