//! The `EXPLAIN (ANALYZE, BUFFERS)` review of the list, search and
//! descendant queries on a library the size of the scan benchmark (P8.x2,
//! `docs/performance.md`). Ignored by default; run with
//! `cargo test -p foxden-db --test explain_review -- --ignored --nocapture`.

use chrono::Duration;
use chrono::Utc;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::MediaType;
use foxden_core::PathCase;
use foxden_core::UserItemData;
use foxden_core::localization::RatingScore;
use foxden_db::ContentRestrictions;
use foxden_db::Database;
use foxden_db::ItemAncestors;
use foxden_db::ItemQuery;
use foxden_db::ItemSortField;
use foxden_db::ParentFilter;
use foxden_db::SortDirection;
use foxden_db::SortSpec;
use foxden_db::ValueFilters;
use sqlx::PgPool;
use uuid::Uuid;

/// Items and their ancestors, built top down.
#[derive(Default)]
struct Tree {
    items: Vec<Item>,
    ancestors: Vec<ItemAncestors>,
}

impl Tree {
    fn add(&mut self, kind: ItemKind, path: &str, parent: Option<&Item>) -> Item {
        let id = ItemId::from_key(kind, path, "/data", PathCase::Sensitive).expect("an id");
        let name = path.rsplit('/').next().unwrap_or(path);
        let mut item = Item::new(id, kind, name);
        item.path = Some(path.to_owned());
        item.names.sort_name = name.to_lowercase();
        item.is_folder = !matches!(kind, ItemKind::Movie | ItemKind::Episode | ItemKind::Audio);
        let mut ancestors = Vec::new();
        if let Some(parent) = parent {
            item.links.parent_id = Some(parent.id);
            item.links.top_parent_id = parent.links.top_parent_id;
            ancestors.push(parent.id);
            let above = self
                .ancestors
                .iter()
                .find(|entry| entry.item == parent.id)
                .map(|entry| entry.ancestors.clone())
                .unwrap_or_default();
            ancestors.extend(above);
        }
        self.ancestors.push(ItemAncestors {
            item: item.id,
            ancestors,
        });
        self.items.push(item.clone());
        item
    }

    /// Replaces the last added item (after setting more fields on it).
    fn update(&mut self, item: Item) {
        if let Some(last) = self
            .items
            .iter_mut()
            .rev()
            .find(|found| found.id == item.id)
        {
            *last = item;
        }
    }
}

struct Library {
    movies: ItemId,
    series: Vec<ItemId>,
}

fn library_folder(tree: &mut Tree, user_root: &Item, name: &str) -> Item {
    let mut folder = tree.add(
        ItemKind::CollectionFolder,
        &format!("/data/root/default/{name}"),
        Some(user_root),
    );
    folder.links.top_parent_id = Some(folder.id);
    tree.update(folder.clone());
    folder
}

/// 2000 movies (genres, studios, ratings), 50 series of 4 seasons of 10
/// episodes, 50 artists of 2 albums of 10 tracks.
fn build_library(tree: &mut Tree) -> Library {
    let root = tree.add(ItemKind::AggregateFolder, "/data/root", None);
    let user_root = tree.add(ItemKind::UserRootFolder, "/data/root/default", Some(&root));
    let movies = library_folder(tree, &user_root, "Movies");
    let shows = library_folder(tree, &user_root, "Shows");
    let music = library_folder(tree, &user_root, "Music");
    add_movies(tree, &movies);
    let series = add_shows(tree, &shows);
    add_music(tree, &music);
    Library {
        movies: movies.id,
        series,
    }
}

fn add_movies(tree: &mut Tree, movies: &Item) {
    let ratings = ["G", "PG", "PG-13", "R"];
    for number in 0..2000 {
        let mut movie = tree.add(
            ItemKind::Movie,
            &format!("/movies/Film {number}.mkv"),
            Some(movies),
        );
        movie.media_type = Some(MediaType::Video);
        movie.values.genres = vec![format!("Genre {}", number % 10)];
        movie.values.studios = vec![format!("Studio {}", number % 40)];
        movie.ratings.official_rating = Some(ratings[number % 4].to_owned());
        movie.ratings.inherited_parental_rating_value =
            Some(i32::try_from(number % 4).expect("small") * 5);
        movie.dates.date_created =
            Utc::now() - Duration::days(i64::try_from(number).expect("small"));
        movie.run_time_ticks = Some(60_000_000_000);
        tree.update(movie);
    }
}

/// 50 series; their ids.
fn add_shows(tree: &mut Tree, shows: &Item) -> Vec<ItemId> {
    let mut series_ids = Vec::new();
    for show in 0..50 {
        let series = tree.add(ItemKind::Series, &format!("/tv/Show {show}"), Some(shows));
        series_ids.push(series.id);
        for season_number in 1..=4 {
            let mut season = tree.add(
                ItemKind::Season,
                &format!("/tv/Show {show}/Season {season_number}"),
                Some(&series),
            );
            season.index_number = Some(season_number);
            season.links.series_id = Some(series.id);
            tree.update(season.clone());
            for episode_number in 1..=10 {
                let path = format!("/tv/Show {show}/Season {season_number}/E{episode_number}.mkv");
                let mut episode = tree.add(ItemKind::Episode, &path, Some(&season));
                episode.media_type = Some(MediaType::Video);
                episode.index_number = Some(episode_number);
                episode.parent_index_number = Some(season_number);
                episode.links.series_id = Some(series.id);
                episode.links.season_id = Some(season.id);
                tree.update(episode);
            }
        }
    }
    series_ids
}

fn add_music(tree: &mut Tree, music: &Item) {
    for band in 0..50 {
        let artist = tree.add(
            ItemKind::MusicArtist,
            &format!("/music/Band {band}"),
            Some(music),
        );
        for album_number in 0..2 {
            let album = tree.add(
                ItemKind::MusicAlbum,
                &format!("/music/Band {band}/Album {album_number}"),
                Some(&artist),
            );
            for track in 0..10 {
                let mut song = tree.add(
                    ItemKind::Audio,
                    &format!("/music/Band {band}/Album {album_number}/{track}.flac"),
                    Some(&album),
                );
                song.media_type = Some(MediaType::Audio);
                song.values.artists = vec![format!("Band {band}")];
                song.values.genres = vec!["Rock".to_owned()];
                tree.update(song);
            }
        }
    }
}

async fn add_user(pool: &PgPool, name: &str) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, username, authentication_provider_id, password_reset_provider_id)
         VALUES ($1, $2, 'Default', 'Default')",
    )
    .bind(id)
    .bind(name)
    .execute(pool)
    .await
    .expect("user");
    id
}

fn sorted(field: ItemSortField, direction: SortDirection) -> Vec<SortSpec> {
    vec![SortSpec { field, direction }]
}

#[foxden_test_database::test]
#[ignore = "a review, not a check: prints query plans"]
async fn explain_list_search_and_descendant_queries(pool: PgPool) {
    let user = add_user(&pool, "admin").await;
    let database = Database::from_pool(pool.clone()).await.expect("migrates");
    let mut tree = Tree::default();
    let library = build_library(&mut tree);
    let items = database.items();
    for chunk in tree.items.chunks(500) {
        items.save_many(chunk).await.expect("saves");
    }
    items
        .save_ancestors(&tree.ancestors)
        .await
        .expect("ancestors");
    for movie in tree
        .items
        .iter()
        .filter(|item| item.kind == ItemKind::Movie)
        .step_by(10)
    {
        let mut data = UserItemData::new(movie.user_data_key.clone());
        data.playback_position_ticks = 6_000_000_000;
        data.last_played_date = Some(Utc::now());
        database.user_data().save(user, &data).await.expect("saves");
    }
    sqlx::query("ANALYZE")
        .execute(&pool)
        .await
        .expect("analyzes");
    let everything = ContentRestrictions {
        user_id: Some(user),
        ..ContentRestrictions::default()
    };
    let restricted = ContentRestrictions {
        user_id: Some(user),
        libraries: Some(vec![library.movies]),
        max_parental_rating: Some(RatingScore {
            score: 10,
            sub_score: None,
        }),
        ..ContentRestrictions::default()
    };
    let base = ItemQuery {
        user_id: Some(user),
        restrictions: Some(everything),
        ..ItemQuery::default()
    };
    let movies = ItemQuery {
        parent: Some(ParentFilter::Descendants(library.movies)),
        include_kinds: vec![ItemKind::Movie],
        sort: sorted(ItemSortField::SortName, SortDirection::Ascending),
        limit: Some(100),
        ..base.clone()
    };
    let queries = [
        ("movies by name, first page", movies.clone()),
        (
            "movies by name, page 15",
            ItemQuery {
                start_index: 1500,
                ..movies.clone()
            },
        ),
        (
            "movies, restricted user",
            ItemQuery {
                restrictions: Some(restricted),
                ..movies.clone()
            },
        ),
        (
            "movies of a genre",
            ItemQuery {
                values: ValueFilters {
                    genres: vec!["Genre 3".to_owned()],
                    ..ValueFilters::default()
                },
                ..movies.clone()
            },
        ),
        (
            "latest movies",
            ItemQuery {
                sort: sorted(ItemSortField::DateCreated, SortDirection::Descending),
                limit: Some(16),
                ..movies.clone()
            },
        ),
        (
            "resume",
            ItemQuery {
                parent: None,
                include_kinds: vec![ItemKind::Movie, ItemKind::Episode],
                is_resumable: Some(true),
                sort: sorted(ItemSortField::DatePlayed, SortDirection::Descending),
                limit: Some(12),
                ..base.clone()
            },
        ),
        (
            "search",
            ItemQuery {
                search_term: Some("film 12".to_owned()),
                limit: Some(20),
                ..base.clone()
            },
        ),
        (
            "search of one letter",
            ItemQuery {
                search_term: Some("f".to_owned()),
                limit: Some(20),
                ..base.clone()
            },
        ),
        (
            "a series' episodes",
            ItemQuery {
                include_kinds: vec![ItemKind::Episode],
                series_id: Some(library.series[7]),
                sort: vec![
                    SortSpec {
                        field: ItemSortField::ParentIndexNumber,
                        direction: SortDirection::Ascending,
                    },
                    SortSpec {
                        field: ItemSortField::IndexNumber,
                        direction: SortDirection::Ascending,
                    },
                ],
                ..base.clone()
            },
        ),
        (
            "next up episodes of every series",
            ItemQuery {
                include_kinds: vec![ItemKind::Episode],
                ancestor_ids: library.series.clone(),
                total_count: foxden_db::TotalCount::Skip,
                ..base.clone()
            },
        ),
        (
            "a library's children",
            ItemQuery {
                parent: Some(ParentFilter::Children(library.movies)),
                limit: Some(100),
                ..base.clone()
            },
        ),
    ];
    for (name, query) in &queries {
        let plan = items.explain(query).await.expect("explains");
        println!("\n=== {name}\n{plan}");
    }
    let counts = ItemQuery {
        is_folder: Some(false),
        is_virtual: Some(false),
        ..base.clone()
    };
    let plan = items
        .explain_descendant_counts(&counts, &library.series)
        .await
        .expect("explains");
    println!("\n=== descendant counts of 50 series\n{plan}");
}

/// Continue Watching and kind-wide sorted pages for a user with every
/// movie and episode started (4000 resumable rows, a twentieth without a
/// date played) beside twenty users who played everything: whether a
/// page is read in index order and stops at its end (2026-12-23,
/// `docs/performance.md`).
#[foxden_test_database::test]
#[ignore = "a review, not a check: prints query plans"]
async fn explain_resume_and_kind_wide_sorts(pool: PgPool) {
    let user = add_user(&pool, "admin").await;
    let database = Database::from_pool(pool.clone()).await.expect("migrates");
    let mut tree = Tree::default();
    build_library(&mut tree);
    let items = database.items();
    for chunk in tree.items.chunks(500) {
        items.save_many(chunk).await.expect("saves");
    }
    items
        .save_ancestors(&tree.ancestors)
        .await
        .expect("ancestors");
    sqlx::query(
        "INSERT INTO user_data (user_id, data_key, playback_position_ticks, last_played_date)
         SELECT $1, user_data_key, 6000000000, CASE WHEN number % 20 <> 0
             THEN now() - number * interval '1 minute' END
         FROM (SELECT user_data_key, row_number() OVER (ORDER BY id) AS number
               FROM items WHERE kind IN ('Movie', 'Episode')) started",
    )
    .bind(user)
    .execute(&pool)
    .await
    .expect("resumable rows");
    for number in 0..20 {
        let other = add_user(&pool, &format!("viewer {number}")).await;
        sqlx::query(
            "INSERT INTO user_data (user_id, data_key, played, play_count, last_played_date)
             SELECT $1, user_data_key, true, 1, now() FROM items",
        )
        .bind(other)
        .execute(&pool)
        .await
        .expect("played rows");
    }
    sqlx::query("ANALYZE")
        .execute(&pool)
        .await
        .expect("analyzes");
    let base = ItemQuery {
        user_id: Some(user),
        restrictions: Some(ContentRestrictions {
            user_id: Some(user),
            ..ContentRestrictions::default()
        }),
        total_count: foxden_db::TotalCount::Skip,
        ..ItemQuery::default()
    };
    let queries = [
        (
            "resume, 12 by date played",
            ItemQuery {
                include_kinds: vec![ItemKind::Movie, ItemKind::Episode],
                is_virtual: Some(false),
                is_resumable: Some(true),
                sort: sorted(ItemSortField::DatePlayed, SortDirection::Descending),
                limit: Some(12),
                ..base.clone()
            },
        ),
        (
            "movies of every library by name, first 100",
            ItemQuery {
                include_kinds: vec![ItemKind::Movie],
                sort: sorted(ItemSortField::SortName, SortDirection::Ascending),
                limit: Some(100),
                ..base.clone()
            },
        ),
        (
            "movies and episodes by play count, first 100",
            ItemQuery {
                include_kinds: vec![ItemKind::Movie, ItemKind::Episode],
                sort: sorted(ItemSortField::PlayCount, SortDirection::Descending),
                limit: Some(100),
                ..base.clone()
            },
        ),
        (
            "movies and episodes by date played, first 100",
            ItemQuery {
                include_kinds: vec![ItemKind::Movie, ItemKind::Episode],
                sort: sorted(ItemSortField::DatePlayed, SortDirection::Descending),
                limit: Some(100),
                ..base.clone()
            },
        ),
        (
            "latest episodes of every library, 16",
            ItemQuery {
                include_kinds: vec![ItemKind::Episode],
                sort: sorted(ItemSortField::DateCreated, SortDirection::Descending),
                limit: Some(16),
                ..base.clone()
            },
        ),
    ];
    for (name, query) in &queries {
        let plan = items.explain(query).await.expect("explains");
        println!("\n=== {name}\n{plan}");
    }
}
