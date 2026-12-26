//! Provider ids, values and people: round trips and change-aware saves.

use std::path::Path;

use chrono::TimeZone;
use chrono::Utc;
use foxden_core::ImageSource;
use foxden_core::ImageType;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemImage;
use foxden_core::ItemKind;
use foxden_core::ItemPerson;
use foxden_core::PathCase;
use foxden_core::PersonKind;
use foxden_core::ProviderIds;
use foxden_db::Database;
use foxden_db::ItemLists;
use foxden_db::ItemQuery;
use sqlx::PgPool;

fn person(name: &str, kind: PersonKind, role: Option<&str>) -> ItemPerson {
    ItemPerson {
        id: foxden_core::person_id(name, Path::new("/config"), PathCase::Insensitive),
        name: name.to_owned(),
        kind,
        role: role.map(str::to_owned),
        sort_order: None,
        image_url: None,
    }
}

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

fn movie(path: &str) -> Item {
    let id = ItemId::from_key(ItemKind::Movie, path, "/config", PathCase::Sensitive).expect("id");
    let mut item = Item::new(id, ItemKind::Movie, "Heat");
    item.path = Some(path.to_owned());
    let time = Utc.timestamp_opt(1_700_000_000, 0).single().expect("time");
    item.dates.date_created = time;
    item.dates.date_modified = time;
    // Loaded ids come back in provider-name order.
    item.provider_ids.set("Imdb", "tt0113277");
    item.provider_ids.set("Tmdb", "949");
    item.values.genres = strings(&["Crime", "Drama"]);
    item.values.studios = strings(&["Warner Bros."]);
    item.values.tags = strings(&["heist"]);
    item.people = vec![
        person("Al Pacino", PersonKind::Actor, Some("Vincent Hanna")),
        person("Robert De Niro", PersonKind::Actor, Some("Neil McCauley")),
        person("Michael Mann", PersonKind::Director, None),
        person("Michael Mann", PersonKind::Writer, None),
    ];
    item
}

/// Row versions of every list table.
async fn row_versions(pool: &PgPool) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT name || ' ' || version FROM (
             SELECT 'provider ' || item_id || provider AS name, xmin::text AS version FROM item_provider_ids
             UNION ALL SELECT 'value ' || id, xmin::text FROM item_values
             UNION ALL SELECT 'link ' || item_id || value_id, xmin::text FROM item_value_links
             UNION ALL SELECT 'person ' || id, xmin::text FROM people
             UNION ALL SELECT 'credit ' || item_id || list_order, xmin::text FROM item_people
         ) AS versions ORDER BY 1",
    )
    .fetch_all(pool)
    .await
    .expect("row versions")
}

#[foxden_test_database::test]
async fn lists_round_trip_and_resave_writes_nothing(pool: PgPool) {
    let db = Database::from_pool(pool.clone()).await.expect("database");
    let items = db.items();
    let heat = movie("/movies/Heat.mkv");
    let mut ronin = movie("/movies/Ronin.mkv");
    ronin.values.genres = strings(&["Action", "Crime"]);
    ronin.people.truncate(2);
    let written = items
        .save_many(&[heat.clone(), ronin.clone()])
        .await
        .unwrap();
    assert_eq!(
        written,
        2 + 4 + 5 + 8 + 3 + 6,
        "items, ids, distinct values, links, people, credits: {written}"
    );
    assert_eq!(
        items.get(heat.id).await.unwrap(),
        Some(heat.clone()),
        "round trip"
    );
    let before = row_versions(&pool).await;
    assert_eq!(
        items.save_many(&[heat.clone(), ronin]).await.unwrap(),
        0,
        "unchanged"
    );
    assert_eq!(row_versions(&pool).await, before, "no row rewritten");
}

/// One item's provider ids alone, as `get` loads them; none for an unknown
/// item.
#[foxden_test_database::test]
async fn provider_ids_load_alone(pool: PgPool) {
    let db = Database::from_pool(pool).await.expect("database");
    let heat = movie("/movies/Heat.mkv");
    db.items().save(&heat).await.expect("saves");
    assert_eq!(
        db.items().provider_ids_of(heat.id).await.expect("loads"),
        heat.provider_ids
    );
    let unknown = movie("/movies/Ronin.mkv").id;
    assert_eq!(
        db.items().provider_ids_of(unknown).await.expect("loads"),
        ProviderIds::default()
    );
}

/// A known name keeps the id it was stored with, whatever id a later
/// save works out for it (as after `EnableNormalizedItemByNameIds`
/// changes): the save still succeeds, and the credit names the stored
/// person.
#[foxden_test_database::test]
async fn known_people_keep_their_stored_ids(pool: PgPool) {
    let db = Database::from_pool(pool.clone()).await.expect("database");
    let items = db.items();
    let heat = movie("/movies/Heat.mkv");
    items.save(&heat).await.unwrap();
    let stored = heat.people[0].id;
    let mut ronin = movie("/movies/Ronin.mkv");
    ronin.people.truncate(1);
    let other = ItemId::from_key(
        ItemKind::Person,
        "/config/metadata/People/A/Al Pacino",
        "/config",
        PathCase::Sensitive,
    )
    .expect("an id");
    assert_ne!(other, stored, "case-sensitive ids differ");
    ronin.people[0].id = other;
    items.save(&ronin).await.expect("saves");
    let loaded = items.get(ronin.id).await.unwrap().expect("stored");
    assert_eq!(loaded.people[0].id, stored, "the stored person");
    assert_eq!(items.person_id("Al Pacino").await.unwrap(), Some(stored));
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM people WHERE name = 'Al Pacino'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 1, "one person");
    assert_eq!(items.person_id("Nobody").await.unwrap(), None);
}

#[foxden_test_database::test]
async fn changes_rewrite_only_what_changed(pool: PgPool) {
    let db = Database::from_pool(pool.clone()).await.expect("database");
    let items = db.items();
    let mut heat = movie("/movies/Heat.mkv");
    items.save(&heat).await.unwrap();
    heat.values.genres = strings(&["Drama", "Crime", "Thriller"]);
    heat.people.pop();
    heat.provider_ids.set("Tmdb", "950");
    let written = items.save(&heat).await.unwrap();
    assert_eq!(
        written,
        1 + 2 + 1 + 1 + 1,
        "new value, two moved links, new link, credit, id"
    );
    assert_eq!(
        items.get(heat.id).await.unwrap(),
        Some(heat.clone()),
        "stored"
    );

    heat.values.tags = strings(&["heist", "heist", ""]);
    items.save(&heat).await.unwrap();
    let stored = items.get(heat.id).await.unwrap().expect("stored");
    assert_eq!(
        stored.values.tags,
        ["heist"],
        "duplicates and blanks dropped"
    );
}

#[test]
fn person_ids_follow_jellyfin_paths() {
    let data = Path::new("/config");
    let expected = ItemId::from_key(
        ItemKind::Person,
        "/config/metadata/People/A/Al Pacino",
        "/config",
        PathCase::Insensitive,
    );
    assert_eq!(
        Some(foxden_core::person_id(
            "Al Pacino",
            data,
            PathCase::Insensitive
        )),
        expected,
        "path"
    );
    assert_eq!(
        foxden_core::person_id("al pacino", data, PathCase::Insensitive),
        foxden_core::person_id("Al Pacino.", data, PathCase::Insensitive),
        "case and a trailing dot ignored"
    );
    let no_letter = ItemId::from_key(
        ItemKind::Person,
        "/config/metadata/People/__",
        "/config",
        PathCase::Insensitive,
    );
    assert_eq!(
        Some(foxden_core::person_id("__", data, PathCase::Insensitive)),
        no_letter,
        "no letter folder"
    );
}

/// Movies at `prefix` with `genres` and the people of the same names,
/// as one library's scan would save them.
fn movies_with(prefix: &str, genres: &[String]) -> Vec<Item> {
    let mut movies = Vec::new();
    for number in 0..20 {
        let mut item = movie(&format!("/{prefix}/{number}.mkv"));
        item.values.genres = genres.to_vec();
        item.people = genres
            .iter()
            .map(|name| person(name, PersonKind::Actor, None))
            .collect();
        movies.push(item);
    }
    movies
}

#[foxden_test_database::test]
async fn libraries_saved_at_once_share_values_without_deadlocks(pool: PgPool) {
    let db = Database::from_pool(pool).await.expect("migrates");
    let items = db.items();
    // Values both libraries use, stored already (a rescan): one library
    // lists many, the other a few in the opposite order, so their
    // statements meet the shared rows in different orders.
    let names: Vec<String> = (0..400).map(|number| format!("Genre {number}")).collect();
    let few: Vec<String> = names.iter().rev().step_by(9).cloned().collect();
    items
        .save_many(&movies_with("existing", &names))
        .await
        .expect("saves");
    for round in 0..30 {
        let first = movies_with(&format!("a{round}"), &names);
        let second = movies_with(&format!("b{round}"), &few);
        let (left, right) = tokio::join!(items.save_many(&first), items.save_many(&second));
        left.expect("the first library saves");
        right.expect("the second library saves");
    }
}

#[foxden_test_database::test]
async fn query_ids_names_the_page_query_loads(pool: PgPool) {
    let db = Database::from_pool(pool.clone()).await.expect("database");
    let items = db.items();
    let paths = ["/movies/Heat.mkv", "/movies/Ronin.mkv", "/movies/Alien.mkv"];
    let movies: Vec<Item> = paths.iter().map(|path| movie(path)).collect();
    items.save_many(&movies).await.unwrap();
    let query = foxden_db::ItemQuery {
        include_kinds: vec![ItemKind::Movie],
        sort: vec![foxden_db::SortSpec {
            field: foxden_db::ItemSortField::SortName,
            direction: foxden_db::SortDirection::Ascending,
        }],
        limit: Some(2),
        ..foxden_db::ItemQuery::default()
    };
    let loaded: Vec<ItemId> = items
        .query(&query)
        .await
        .unwrap()
        .items
        .iter()
        .map(|item| item.id)
        .collect();
    assert_eq!(loaded.len(), 2);
    assert_eq!(items.query_ids(&query).await.unwrap(), loaded);
}

/// A load asking for no optional list leaves out the credits, provider
/// ids, genres, studios and tags, and still has the artists and images;
/// the default load has everything.
#[foxden_test_database::test]
async fn loads_fill_only_the_lists_asked_for(pool: PgPool) {
    let db = Database::from_pool(pool.clone()).await.expect("database");
    let items = db.items();
    let mut heat = movie("/movies/Heat.mkv");
    heat.values.artists = strings(&["Moby"]);
    heat.values.album_artists = strings(&["Various Artists"]);
    heat.images = vec![ItemImage {
        kind: ImageType::Primary,
        path: "/movies/Heat-poster.jpg".to_owned(),
        date_modified: Some(heat.dates.date_created),
        width: 0,
        height: 0,
        blurhash: None,
        source: ImageSource::Folder,
    }];
    items.save(&heat).await.unwrap();
    let mut basic = heat.clone();
    basic.people.clear();
    basic.provider_ids = ProviderIds::default();
    basic.values.genres.clear();
    basic.values.studios.clear();
    basic.values.tags.clear();
    let shown = items
        .get_many_with(&[heat.id], ItemLists::BASIC)
        .await
        .unwrap();
    assert_eq!(shown, [basic.clone()], "artists and images only");
    let query = ItemQuery {
        ids: vec![heat.id],
        ..ItemQuery::default()
    };
    assert_eq!(
        items.query(&query).await.unwrap().items,
        [heat.clone()],
        "every list by default"
    );
    let people_only = ItemQuery {
        lists: ItemLists {
            people: true,
            ..ItemLists::BASIC
        },
        ..query
    };
    basic.people.clone_from(&heat.people);
    assert_eq!(items.query(&people_only).await.unwrap().items, [basic]);
}
