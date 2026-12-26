//! `ItemQuery` content restrictions and the `/Items` filters (P8.1a).

use chrono::Duration;
use chrono::TimeZone;
use chrono::Utc;
use foxden_core::AudioData;
use foxden_core::ExtraType;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::ItemPerson;
use foxden_core::PathCase;
use foxden_core::PersonKind;
use foxden_core::SeriesData;
use foxden_core::SeriesStatus;
use foxden_core::localization::RatingScore;
use foxden_db::ContentRestrictions;
use foxden_db::Database;
use foxden_db::ItemQuery;
use foxden_db::ItemSortField;
use foxden_db::ParentFilter;
use foxden_db::PresenceFilters;
use foxden_db::RatingFilters;
use foxden_db::SortDirection;
use foxden_db::SortSpec;
use foxden_db::ValueFilters;
use sqlx::PgPool;
use uuid::Uuid;

fn new_item(kind: ItemKind, path: &str, name: &str, library: Option<&Item>) -> Item {
    let id = ItemId::from_key(kind, path, "/config", PathCase::Sensitive).expect("kind has a type");
    let mut item = Item::new(id, kind, name);
    item.path = Some(path.to_owned());
    item.names.sort_name = name.to_lowercase();
    item.links.parent_id = library.map(|library| library.id);
    item.links.top_parent_id = library.map(|library| library.id);
    item
}

fn person(name: &str, kind: PersonKind) -> ItemPerson {
    ItemPerson {
        id: foxden_core::person_id(name, "/config".as_ref(), PathCase::Sensitive),
        name: name.to_owned(),
        kind,
        role: None,
        sort_order: None,
        image_url: None,
    }
}

/// Libraries "Movies" (Heat, Amélie, the series Expanse with one unaired
/// episode, Heat's trailer and featurette, Amélie's theme song) and "Kids"
/// (Bluey); music (an album, a track, two artists) and a genre item
/// outside any library. Erin rated Heat 9 and Amélie 3.
struct Fixture {
    db: Database,
    movies: Item,
    kids: Item,
    heat: Item,
    amelie: Item,
    expanse: Item,
    episode: Item,
    bluey: Item,
    daft_punk: Item,
    romanthony: Item,
    album: Item,
    crime: Item,
    user: Uuid,
}

fn heat(movies: &Item) -> Item {
    let mut heat = new_item(ItemKind::Movie, "/movies/Heat.mkv", "Heat", Some(movies));
    heat.ratings.official_rating = Some("R".to_owned());
    heat.ratings.inherited_parental_rating_value = Some(17);
    heat.ratings.community_rating = Some(8.3);
    heat.ratings.critic_rating = Some(87.0);
    heat.overview = Some("Cops and robbers.".to_owned());
    heat.provider_ids.set("Imdb", "tt0113277");
    heat.values.genres = vec!["Crime".to_owned()];
    heat.values.studios = vec!["Warner Bros.".to_owned()];
    heat.values.tags = vec!["Heist".to_owned()];
    heat.people = vec![
        person("Al Pacino", PersonKind::Actor),
        person("Michael Mann", PersonKind::Director),
    ];
    heat.is_locked = true;
    heat.dates.production_year = Some(1995);
    heat.dates.date_last_saved = Some(Utc::now() - Duration::days(3));
    heat
}

fn amelie(movies: &Item) -> Item {
    let mut amelie = new_item(
        ItemKind::Movie,
        "/movies/Amélie.mkv",
        "Amélie",
        Some(movies),
    );
    // Not a rating with a score.
    amelie.ratings.official_rating = Some("NR".to_owned());
    amelie.ratings.unrated_type = Some("Movie".to_owned());
    amelie.values.genres = vec!["Comédie".to_owned()];
    amelie.values.tags = vec!["Sécret".to_owned()];
    amelie.provider_ids.set("Tmdb", "194");
    amelie.people = vec![person("Al Pacino", PersonKind::Director)];
    amelie
}

fn extra(owner: &Item, name: &str, extra_type: ExtraType, movies: &Item) -> Item {
    let path = format!("/movies/extras/{name}.mkv");
    let mut extra = new_item(ItemKind::Video, &path, name, None);
    extra.links.owner_id = Some(owner.id);
    extra.links.top_parent_id = Some(movies.id);
    extra.extra_type = Some(extra_type);
    extra
}

/// The continuing series Expanse (tagged "Space") and its unaired pilot.
fn series(movies: &Item) -> [Item; 2] {
    let mut expanse = new_item(ItemKind::Series, "/movies/Expanse", "Expanse", Some(movies));
    expanse.values.tags = vec!["Space".to_owned()];
    expanse.series = Some(SeriesData {
        status: Some(SeriesStatus::Continuing),
        ..SeriesData::default()
    });
    let mut episode = new_item(
        ItemKind::Episode,
        "/movies/Expanse/E1.mkv",
        "Pilot",
        Some(movies),
    );
    episode.links.parent_id = Some(expanse.id);
    episode.links.series_id = Some(expanse.id);
    episode.dates.premiere_date = Some(Utc::now() + Duration::days(30));
    [expanse, episode]
}

fn music() -> [Item; 4] {
    let daft_punk = new_item(ItemKind::MusicArtist, "/music/Daft Punk", "Daft Punk", None);
    let romanthony = new_item(
        ItemKind::MusicArtist,
        "/music/Romanthony",
        "Romanthony",
        None,
    );
    let album = new_item(ItemKind::MusicAlbum, "/music/Discovery", "Discovery", None);
    let mut track = new_item(
        ItemKind::Audio,
        "/music/Discovery/01.flac",
        "One More Time",
        None,
    );
    track.audio = Some(AudioData {
        album: Some("Discovery".to_owned()),
        ..AudioData::default()
    });
    track.values.artists = vec!["Daft Punk".to_owned(), "Romanthony".to_owned()];
    track.values.album_artists = vec!["Daft Punk".to_owned()];
    [daft_punk, romanthony, album, track]
}

async fn fixture(pool: PgPool) -> Fixture {
    // Boxed: the saves' futures make it too large to keep on each test's
    // stack.
    Box::pin(build_fixture(pool)).await
}

async fn build_fixture(pool: PgPool) -> Fixture {
    let db = Database::from_pool(pool.clone()).await.expect("migrates");
    let mut movies = new_item(ItemKind::CollectionFolder, "/movies", "Movies", None);
    let mut kids = new_item(ItemKind::CollectionFolder, "/kids", "Kids", None);
    // A library is its own top parent, as the scanner stores it.
    movies.links.top_parent_id = Some(movies.id);
    kids.links.top_parent_id = Some(kids.id);
    let heat = heat(&movies);
    let amelie = amelie(&movies);
    let [expanse, episode] = series(&movies);
    let mut bluey = new_item(ItemKind::Movie, "/kids/Bluey.mkv", "Bluey", Some(&kids));
    bluey.ratings.official_rating = Some("TV-Y".to_owned());
    bluey.ratings.inherited_parental_rating_value = Some(0);
    bluey.dates.premiere_date = Utc.with_ymd_and_hms(2018, 10, 1, 0, 0, 0).single();
    let extras = [
        extra(&heat, "Heat trailer", ExtraType::Trailer, &movies),
        extra(&heat, "Making Heat", ExtraType::Featurette, &movies),
        extra(&amelie, "Amélie theme", ExtraType::ThemeSong, &movies),
    ];
    let [daft_punk, romanthony, album, track] = music();
    let crime = new_item(
        ItemKind::Genre,
        "/config/metadata/Genre/CRIME",
        // Matched by clean name: the genre item's name differs in case.
        "CRIME",
        None,
    );
    let mut items = vec![
        movies.clone(),
        kids.clone(),
        heat.clone(),
        amelie.clone(),
        expanse.clone(),
        episode.clone(),
        bluey.clone(),
        daft_punk.clone(),
        romanthony.clone(),
        album.clone(),
        track,
        crime.clone(),
    ];
    items.extend(extras);
    for item in &items {
        db.items().save(item).await.expect("saves");
    }
    let user = add_ratings(&pool, &[(&heat, 9.0), (&amelie, 3.0)]).await;
    Fixture {
        db,
        movies,
        kids,
        heat,
        amelie,
        expanse,
        episode,
        bluey,
        daft_punk,
        romanthony,
        album,
        crime,
        user,
    }
}

/// A user who rated each item.
async fn add_ratings(pool: &PgPool, ratings: &[(&Item, f64)]) -> Uuid {
    let user = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, username, authentication_provider_id, password_reset_provider_id)
         VALUES ($1, 'erin', 'Default', 'Default')",
    )
    .bind(user)
    .execute(pool)
    .await
    .expect("user");
    for (item, rating) in ratings {
        sqlx::query("INSERT INTO user_data (user_id, data_key, rating) VALUES ($1, $2, $3)")
            .bind(user)
            .bind(&item.user_data_key)
            .bind(rating)
            .execute(pool)
            .await
            .expect("user data");
    }
    user
}

async fn names(fixture: &Fixture, query: ItemQuery) -> Vec<String> {
    let page = fixture.db.items().query(&query).await.expect("query runs");
    page.items.into_iter().map(|item| item.names.name).collect()
}

fn movies_query() -> ItemQuery {
    ItemQuery {
        include_kinds: vec![ItemKind::Movie],
        ..ItemQuery::default()
    }
}

#[foxden_test_database::test]
async fn libraries_limit_queries_over_everything(pool: PgPool) {
    let f = fixture(pool).await;
    let restrictions = ContentRestrictions {
        libraries: Some(vec![f.kids.id]),
        ..ContentRestrictions::default()
    };
    let everything = ItemQuery {
        restrictions: Some(restrictions.clone()),
        ..ItemQuery::default()
    };
    assert_eq!(names(&f, everything).await, ["Bluey"]);
    // Listed items outside the user's libraries are dropped; items outside
    // every library (genres, artists) are not.
    let listed = ItemQuery {
        restrictions: Some(restrictions),
        ids: vec![f.heat.id, f.bluey.id, f.crime.id],
        ..ItemQuery::default()
    };
    assert_eq!(names(&f, listed).await, ["Bluey", "CRIME"]);
    let all = ItemQuery {
        restrictions: Some(ContentRestrictions::default()),
        ..movies_query()
    };
    assert_eq!(names(&f, all).await, ["Amélie", "Bluey", "Heat"]);
    // A user query over everything leaves out the libraries themselves,
    // extras and items outside every library, as Jellyfin's top parents.
    let everything = ItemQuery {
        restrictions: Some(ContentRestrictions::default()),
        ..ItemQuery::default()
    };
    assert_eq!(
        names(&f, everything).await,
        ["Amélie", "Bluey", "Expanse", "Heat", "Pilot"]
    );
    let without_user = ItemQuery::default();
    assert_eq!(names(&f, without_user).await.len(), 15, "everything");
}

#[foxden_test_database::test]
async fn parental_rating_and_unrated_restrictions(pool: PgPool) {
    let f = fixture(pool).await;
    let limited = |restrictions: ContentRestrictions| ItemQuery {
        restrictions: Some(restrictions),
        ..movies_query()
    };
    let max_pg13 = ContentRestrictions {
        max_parental_rating: Some(RatingScore {
            score: 13,
            sub_score: None,
        }),
        ..ContentRestrictions::default()
    };
    assert_eq!(names(&f, limited(max_pg13)).await, ["Amélie", "Bluey"]);
    let no_unrated_movies = ContentRestrictions {
        blocked_unrated: vec!["Movie".to_owned()],
        ..ContentRestrictions::default()
    };
    assert_eq!(
        names(&f, limited(no_unrated_movies)).await,
        ["Bluey", "Heat"]
    );
    let max_17_sub_1 = ContentRestrictions {
        max_parental_rating: Some(RatingScore {
            score: 17,
            sub_score: Some(1),
        }),
        ..ContentRestrictions::default()
    };
    assert_eq!(
        names(&f, limited(max_17_sub_1)).await.len(),
        3,
        "17 <= 17.1"
    );
    let max_17 = ContentRestrictions {
        max_parental_rating: Some(RatingScore {
            score: 17,
            sub_score: None,
        }),
        ..ContentRestrictions::default()
    };
    assert_eq!(names(&f, limited(max_17)).await.len(), 3, "17 <= 17");
    // Items without an unrated kind are never blocked as unrated.
    let series = ItemQuery {
        restrictions: Some(ContentRestrictions {
            blocked_unrated: vec!["Movie".to_owned(), "Series".to_owned()],
            ..ContentRestrictions::default()
        }),
        include_kinds: vec![ItemKind::Series],
        ..ItemQuery::default()
    };
    assert_eq!(names(&f, series).await, ["Expanse"]);
}

#[foxden_test_database::test]
async fn tags_restrict_items_and_their_series(pool: PgPool) {
    let f = fixture(pool).await;
    let in_movies = |restrictions: ContentRestrictions| ItemQuery {
        restrictions: Some(restrictions),
        parent: Some(ParentFilter::Children(f.movies.id)),
        ..ItemQuery::default()
    };
    let blocked = ContentRestrictions {
        blocked_tags: vec!["secret".to_owned(), "space".to_owned()],
        ..ContentRestrictions::default()
    };
    assert_eq!(names(&f, in_movies(blocked.clone())).await, ["Heat"]);
    let episodes = ItemQuery {
        restrictions: Some(blocked),
        include_kinds: vec![ItemKind::Episode],
        ..ItemQuery::default()
    };
    assert!(names(&f, episodes).await.is_empty(), "series tag blocks");
    let allowed = ContentRestrictions {
        allowed_tags: vec!["space".to_owned()],
        ..ContentRestrictions::default()
    };
    let everything = ItemQuery {
        restrictions: Some(allowed),
        ..ItemQuery::default()
    };
    assert_eq!(names(&f, everything).await, ["Expanse", "Pilot"]);
}

#[foxden_test_database::test]
async fn versions_pass_their_owners_restrictions(pool: PgPool) {
    let f = fixture(pool).await;
    // A version of Heat (ADR 0080): owned, no extra type, and no rating
    // or tags of its own.
    let mut version = new_item(ItemKind::Video, "/movies/Heat - 2160p.mkv", "2160p", None);
    version.links.owner_id = Some(f.heat.id);
    version.links.top_parent_id = Some(f.movies.id);
    f.db.items().save(&version).await.expect("saves");
    let trailer = extra(&f.heat, "Heat trailer", ExtraType::Trailer, &f.movies);
    let by_id = |restrictions: ContentRestrictions, id: ItemId| ItemQuery {
        restrictions: Some(restrictions),
        ids: vec![id],
        ..ItemQuery::default()
    };
    let max_pg = ContentRestrictions {
        max_parental_rating: Some(RatingScore {
            score: 10,
            sub_score: None,
        }),
        ..ContentRestrictions::default()
    };
    assert!(
        names(&f, by_id(max_pg.clone(), version.id))
            .await
            .is_empty(),
        "Heat is rated R"
    );
    let no_heists = ContentRestrictions {
        blocked_tags: vec!["heist".to_owned()],
        ..ContentRestrictions::default()
    };
    assert!(
        names(&f, by_id(no_heists, version.id)).await.is_empty(),
        "Heat is tagged Heist"
    );
    let max_r = ContentRestrictions {
        max_parental_rating: Some(RatingScore {
            score: 17,
            sub_score: None,
        }),
        ..ContentRestrictions::default()
    };
    assert_eq!(names(&f, by_id(max_r, version.id)).await, ["2160p"]);
    assert_eq!(
        names(&f, by_id(ContentRestrictions::default(), version.id)).await,
        ["2160p"]
    );
    // Extras keep only their own restrictions.
    assert_eq!(names(&f, by_id(max_pg, trailer.id)).await, ["Heat trailer"]);
}

#[foxden_test_database::test]
async fn likes_and_favorites_or_likes(pool: PgPool) {
    let f = fixture(pool).await;
    let rated = |query: ItemQuery| ItemQuery {
        user_id: Some(f.user),
        include_kinds: vec![ItemKind::Movie],
        ..query
    };
    let liked = rated(ItemQuery {
        is_liked: Some(true),
        ..ItemQuery::default()
    });
    assert_eq!(names(&f, liked).await, ["Heat"]);
    let disliked = rated(ItemQuery {
        is_liked: Some(false),
        ..ItemQuery::default()
    });
    assert_eq!(names(&f, disliked).await, ["Amélie"]);
    let favorite_or_liked = rated(ItemQuery {
        is_favorite_or_liked: Some(true),
        ..ItemQuery::default()
    });
    assert_eq!(names(&f, favorite_or_liked).await, ["Heat"]);
    let neither = rated(ItemQuery {
        is_favorite_or_liked: Some(false),
        ..ItemQuery::default()
    });
    assert_eq!(names(&f, neither).await, ["Amélie", "Bluey"]);
}

#[foxden_test_database::test]
async fn name_ranges_compare_sort_names(pool: PgPool) {
    let f = fixture(pool).await;
    let from_b = ItemQuery {
        name_starts_with_or_greater: Some("BLUEY".to_owned()),
        ..movies_query()
    };
    assert_eq!(names(&f, from_b).await, ["Bluey", "Heat"]);
    let before_h = ItemQuery {
        name_less_than: Some("Heat".to_owned()),
        ..movies_query()
    };
    assert_eq!(names(&f, before_h).await, ["Amélie", "Bluey"]);
    let blank = ItemQuery {
        name_less_than: Some(" ".to_owned()),
        ..movies_query()
    };
    assert_eq!(names(&f, blank).await.len(), 3, "blank means no filter");
}

#[foxden_test_database::test]
async fn rating_filters(pool: PgPool) {
    let f = fixture(pool).await;
    let with = |ratings: RatingFilters| ItemQuery {
        ratings,
        ..movies_query()
    };
    let checks = [
        (
            RatingFilters {
                min_community_rating: Some(8.0),
                ..RatingFilters::default()
            },
            vec!["Heat"],
        ),
        (
            RatingFilters {
                min_critic_rating: Some(90.0),
                ..RatingFilters::default()
            },
            vec![],
        ),
        (
            RatingFilters {
                official_ratings: vec!["TV-Y".to_owned(), "PG".to_owned()],
                ..RatingFilters::default()
            },
            vec!["Bluey"],
        ),
        (
            RatingFilters {
                has_official_rating: Some(false),
                ..RatingFilters::default()
            },
            vec![],
        ),
        (
            RatingFilters {
                has_parental_rating: Some(true),
                ..RatingFilters::default()
            },
            vec!["Bluey", "Heat"],
        ),
        (
            RatingFilters {
                min_parental_rating: Some(RatingScore {
                    score: 1,
                    sub_score: None,
                }),
                ..RatingFilters::default()
            },
            vec!["Amélie", "Heat"],
        ),
    ];
    for (filters, expected) in checks {
        let description = format!("{filters:?}");
        assert_eq!(names(&f, with(filters)).await, expected, "{description}");
    }
}

#[foxden_test_database::test]
async fn presence_filters(pool: PgPool) {
    let f = fixture(pool).await;
    let with = |presence: PresenceFilters| ItemQuery {
        presence,
        ..movies_query()
    };
    let checks = [
        (
            PresenceFilters {
                has_overview: Some(true),
                ..PresenceFilters::default()
            },
            vec!["Heat"],
        ),
        (
            PresenceFilters {
                has_imdb_id: Some(false),
                ..PresenceFilters::default()
            },
            vec!["Amélie", "Bluey"],
        ),
        (
            PresenceFilters {
                has_tmdb_id: Some(true),
                ..PresenceFilters::default()
            },
            vec!["Amélie"],
        ),
        (
            PresenceFilters {
                has_trailer: Some(true),
                ..PresenceFilters::default()
            },
            vec!["Heat"],
        ),
        (
            PresenceFilters {
                has_special_feature: Some(true),
                ..PresenceFilters::default()
            },
            vec!["Heat"],
        ),
        (
            PresenceFilters {
                has_theme_song: Some(true),
                ..PresenceFilters::default()
            },
            vec!["Amélie"],
        ),
        (
            PresenceFilters {
                has_theme_video: Some(false),
                ..PresenceFilters::default()
            },
            vec!["Amélie", "Bluey", "Heat"],
        ),
        (
            PresenceFilters {
                has_any_provider_id: Some(false),
                ..PresenceFilters::default()
            },
            vec!["Bluey"],
        ),
        (
            PresenceFilters {
                has_any_provider_id: Some(true),
                ..PresenceFilters::default()
            },
            vec!["Amélie", "Heat"],
        ),
    ];
    for (filters, expected) in checks {
        assert_eq!(names(&f, with(filters)).await, expected, "{filters:?}");
    }
}

#[foxden_test_database::test]
async fn names_and_ids_of_linked_values(pool: PgPool) {
    let f = fixture(pool).await;
    let with = |values: ValueFilters| ItemQuery {
        values,
        ..ItemQuery::default()
    };
    // Names compare as clean values: diacritics and case are ignored.
    let comedy = ValueFilters {
        genres: vec!["COMEDIE".to_owned()],
        ..ValueFilters::default()
    };
    assert_eq!(names(&f, with(comedy)).await, ["Amélie"]);
    let crime = ValueFilters {
        genre_ids: vec![f.crime.id],
        ..ValueFilters::default()
    };
    assert_eq!(names(&f, with(crime)).await, ["Heat"]);
    let warner = ValueFilters {
        studios: vec!["warner bros.".to_owned()],
        tags: vec!["HEIST".to_owned()],
        ..ValueFilters::default()
    };
    assert_eq!(names(&f, with(warner)).await, ["Heat"]);
    let by_artist = |values: ValueFilters| ItemQuery {
        include_kinds: vec![ItemKind::Audio],
        values,
        ..ItemQuery::default()
    };
    let romanthony = vec![f.romanthony.id];
    let daft_punk = vec![f.daft_punk.id];
    let artist_checks = [
        // Romanthony is an artist of the track but not its album artist.
        (
            ValueFilters {
                artist_ids: romanthony.clone(),
                ..ValueFilters::default()
            },
            1,
        ),
        (
            ValueFilters {
                album_artist_ids: romanthony.clone(),
                ..ValueFilters::default()
            },
            0,
        ),
        (
            ValueFilters {
                contributing_artist_ids: romanthony,
                ..ValueFilters::default()
            },
            1,
        ),
        (
            ValueFilters {
                contributing_artist_ids: daft_punk.clone(),
                ..ValueFilters::default()
            },
            0,
        ),
        (
            ValueFilters {
                exclude_artist_ids: daft_punk,
                ..ValueFilters::default()
            },
            0,
        ),
        (
            ValueFilters {
                album_ids: vec![f.album.id],
                ..ValueFilters::default()
            },
            1,
        ),
    ];
    for (values, count) in artist_checks {
        let description = format!("{values:?}");
        assert_eq!(
            names(&f, by_artist(values)).await.len(),
            count,
            "{description}"
        );
    }
}

#[foxden_test_database::test]
async fn people_by_id_name_and_kind(pool: PgPool) {
    let f = fixture(pool).await;
    let pacino = foxden_core::person_id("Al Pacino", "/config".as_ref(), PathCase::Sensitive);
    let with = |values: ValueFilters| ItemQuery {
        values,
        ..ItemQuery::default()
    };
    let by_id = ValueFilters {
        person_ids: vec![pacino.as_uuid()],
        ..ValueFilters::default()
    };
    assert_eq!(names(&f, with(by_id)).await, ["Amélie", "Heat"]);
    let acting = ValueFilters {
        person_ids: vec![pacino.as_uuid()],
        person_kinds: vec![PersonKind::Actor],
        ..ValueFilters::default()
    };
    assert_eq!(names(&f, with(acting)).await, ["Heat"]);
    let by_name = ValueFilters {
        person: Some("Michael Mann".to_owned()),
        ..ValueFilters::default()
    };
    assert_eq!(names(&f, with(by_name)).await, ["Heat"]);
}

#[foxden_test_database::test]
async fn status_lock_dates_and_airing(pool: PgPool) {
    let f = fixture(pool).await;
    let continuing = ItemQuery {
        series_statuses: vec![SeriesStatus::Continuing],
        ..ItemQuery::default()
    };
    assert_eq!(names(&f, continuing).await, ["Expanse"]);
    let ended = ItemQuery {
        series_statuses: vec![SeriesStatus::Ended],
        ..ItemQuery::default()
    };
    assert!(names(&f, ended).await.is_empty(), "no ended series");
    let locked = ItemQuery {
        is_locked: Some(true),
        ..ItemQuery::default()
    };
    assert_eq!(names(&f, locked).await, ["Heat"]);
    let saved = ItemQuery {
        min_date_last_saved: Some(Utc::now() - Duration::days(4)),
        ..ItemQuery::default()
    };
    assert_eq!(names(&f, saved).await, ["Heat"]);
    let unaired = ItemQuery {
        is_unaired: Some(true),
        ..ItemQuery::default()
    };
    assert_eq!(names(&f, unaired).await, [f.episode.names.name.as_str()]);
    let aired = ItemQuery {
        is_unaired: Some(false),
        ..ItemQuery::default()
    };
    assert_eq!(names(&f, aired).await, ["Bluey"], "premiered in 2018");
    // Unused fixture items keep their place in the scenario.
    assert_ne!(f.expanse.id, f.amelie.id, "distinct items");
}

#[foxden_test_database::test]
async fn restrictions_come_from_the_user(pool: PgPool) {
    let db = Database::from_pool(pool.clone()).await.expect("migrates");
    let library = Uuid::new_v4();
    let user = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, username, authentication_provider_id, password_reset_provider_id,
                            enable_all_folders, max_parental_rating_score, max_parental_rating_sub_score)
         VALUES ($1, 'kid', 'Default', 'Default', false, 10, 2)",
    )
    .bind(user)
    .execute(&pool)
    .await
    .expect("user");
    sqlx::query(
        "INSERT INTO user_preferences (user_id, kind, values) VALUES
             ($1, 'EnabledFolders', ARRAY[$2, 'not an id']),
             ($1, 'BlockUnratedItems', ARRAY['Movie', 'Other']),
             ($1, 'BlockedTags', ARRAY['  ', 'Sécret']),
             ($1, 'AllowedTags', ARRAY['Kids'])",
    )
    .bind(user)
    .bind(library.simple().to_string())
    .execute(&pool)
    .await
    .expect("preferences");
    let details = db.users().details(&[user]).await.expect("loads");
    let restrictions = ContentRestrictions::for_user(&details[0]);
    assert_eq!(
        restrictions,
        ContentRestrictions {
            user_id: Some(user),
            libraries: Some(vec![ItemId::from_uuid(library)]),
            max_parental_rating: Some(RatingScore {
                score: 10,
                sub_score: Some(2),
            }),
            blocked_unrated: vec!["Movie".to_owned()],
            blocked_tags: vec!["secret".to_owned()],
            allowed_tags: vec!["kids".to_owned()],
            without_user: false,
        }
    );
    sqlx::query("UPDATE users SET enable_all_folders = true")
        .execute(&pool)
        .await
        .expect("update");
    let details = db.users().details(&[user]).await.expect("loads");
    assert_eq!(
        ContentRestrictions::for_user(&details[0]).libraries,
        None,
        "all folders"
    );
}

#[foxden_test_database::test]
async fn jellyfins_sort_keys(pool: PgPool) {
    let f = fixture(pool).await;
    let sorted = |field: ItemSortField, direction: SortDirection| ItemQuery {
        user_id: Some(f.user),
        sort: vec![SortSpec { field, direction }],
        ..movies_query()
    };
    // The inherited score, unrated first.
    let by_rating = sorted(ItemSortField::OfficialRating, SortDirection::Ascending);
    assert_eq!(names(&f, by_rating).await, ["Amélie", "Bluey", "Heat"]);
    // Without a premiere date, January 1 of the production year.
    let by_date = sorted(ItemSortField::PremiereDate, SortDirection::Ascending);
    assert_eq!(names(&f, by_date).await, ["Amélie", "Heat", "Bluey"]);
    let by_studio = sorted(ItemSortField::Studio, SortDirection::Descending);
    assert_eq!(names(&f, by_studio).await[0], "Heat");
    for field in [
        ItemSortField::Album,
        ItemSortField::Artist,
        ItemSortField::AlbumArtist,
        ItemSortField::VideoBitRate,
        ItemSortField::IsUnplayed,
    ] {
        let query = sorted(field, SortDirection::Ascending);
        assert_eq!(names(&f, query).await.len(), 3, "{field:?} sorts");
    }
}

#[foxden_test_database::test]
async fn music_sorts_by_album_and_first_artist(pool: PgPool) {
    let f = fixture(pool).await;
    let new_track = |path: &str, name: &str, album: Option<&str>, artists: &[&str]| {
        let mut track = new_item(ItemKind::Audio, path, name, None);
        track.audio = Some(AudioData {
            album: album.map(str::to_owned),
            ..AudioData::default()
        });
        track.values.artists = artists.iter().map(|artist| (*artist).to_owned()).collect();
        track.values.album_artists = track.values.artists.clone();
        track.values.studios = track.values.artists.clone();
        track
    };
    // Beside the fixture's "One More Time" (Discovery; Daft Punk, then
    // Romanthony; album artist Daft Punk; no studio).
    let tracks = [
        new_track(
            "/music/Discovery/02.flac",
            "Aerodynamic",
            Some("Discovery"),
            &["Daft Punk"],
        ),
        new_track(
            "/music/Homework/07.flac",
            "Around the World",
            Some("Homework"),
            &["Romanthony", "Daft Punk"],
        ),
        new_track("/music/Untitled.flac", "Untitled", None, &[]),
    ];
    for saved in &tracks {
        f.db.items().save(saved).await.expect("saves");
    }
    let sorted = |field: ItemSortField, direction: SortDirection| ItemQuery {
        include_kinds: vec![ItemKind::Audio],
        sort: vec![
            SortSpec { field, direction },
            SortSpec {
                field: ItemSortField::SortName,
                direction: SortDirection::Ascending,
            },
        ],
        ..ItemQuery::default()
    };
    // No album first; ties by sort name.
    assert_eq!(
        names(&f, sorted(ItemSortField::Album, SortDirection::Ascending)).await,
        [
            "Untitled",
            "Aerodynamic",
            "One More Time",
            "Around the World"
        ]
    );
    // By the first value only; none last descending.
    for field in [ItemSortField::Artist, ItemSortField::Studio] {
        assert_eq!(
            names(&f, sorted(field, SortDirection::Descending)).await,
            [
                "Around the World",
                "Aerodynamic",
                "One More Time",
                "Untitled"
            ],
            "{field:?}"
        );
    }
    assert_eq!(
        names(
            &f,
            sorted(ItemSortField::AlbumArtist, SortDirection::Ascending)
        )
        .await,
        [
            "Untitled",
            "Aerodynamic",
            "One More Time",
            "Around the World"
        ]
    );
}

#[foxden_test_database::test]
async fn image_types_keep_items_with_such_an_image(pool: PgPool) {
    use foxden_core::ImageType;
    use foxden_core::ItemImage;

    let fixture = fixture(pool).await;
    let mut heat = fixture.heat.clone();
    heat.images = vec![ItemImage::new(
        ImageType::Primary,
        "/movies/heat.jpg".to_owned(),
        None,
    )];
    let mut amelie = fixture.amelie.clone();
    amelie.images = vec![ItemImage::new(
        ImageType::Thumb,
        "/movies/amelie.jpg".to_owned(),
        None,
    )];
    for item in [&heat, &amelie] {
        fixture
            .db
            .items()
            .save_images(item)
            .await
            .expect("saves images");
    }
    let with = |kinds: Vec<ImageType>| ItemQuery {
        image_types: kinds,
        sort: vec![SortSpec {
            field: ItemSortField::SortName,
            direction: SortDirection::Ascending,
        }],
        ..movies_query()
    };
    assert_eq!(
        names(&fixture, with(vec![ImageType::Thumb])).await,
        ["Amélie"],
        "thumbs"
    );
    assert_eq!(
        names(&fixture, with(vec![ImageType::Primary, ImageType::Thumb])).await,
        ["Amélie", "Heat"],
        "either type"
    );
    assert!(
        names(&fixture, with(vec![ImageType::Backdrop]))
            .await
            .is_empty(),
        "none"
    );
}
