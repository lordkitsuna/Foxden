//! `ItemRepository::extra_counts`, `artists_named` and
//! `recently_played_series`.

use foxden_core::ExtraType;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::LibraryOptions;
use foxden_core::PathCase;
use foxden_db::Database;
use foxden_db::ExtraCount;
use sqlx::PgPool;
use uuid::Uuid;

fn item(kind: ItemKind, path: &str, name: &str) -> Item {
    let id = ItemId::from_key(kind, path, "/config", PathCase::Sensitive).expect("has a type");
    let mut item = Item::new(id, kind, name);
    item.path = Some(path.to_owned());
    item
}

fn extra(owner: &Item, path: &str, extra_type: ExtraType) -> Item {
    let mut extra = item(ItemKind::Video, path, path);
    extra.extra_type = Some(extra_type);
    extra.links.owner_id = Some(owner.id);
    extra
}

#[foxden_test_database::test]
async fn extras_are_counted_by_owner_and_kind(pool: PgPool) {
    let db = Database::from_pool(pool).await.expect("migrates");
    let heat = item(ItemKind::Movie, "/m/Heat/Heat.mkv", "Heat");
    let alien = item(ItemKind::Movie, "/m/Alien/Alien.mkv", "Alien");
    let other = item(ItemKind::Movie, "/m/Other/Other.mkv", "Other");
    let extras = [
        extra(&heat, "/m/Heat/trailers/a.mkv", ExtraType::Trailer),
        extra(&heat, "/m/Heat/trailers/b.mkv", ExtraType::Trailer),
        extra(&heat, "/m/Heat/featurettes/c.mkv", ExtraType::Featurette),
        extra(&alien, "/m/Alien/shorts/d.mkv", ExtraType::Short),
        extra(&other, "/m/Other/trailers/e.mkv", ExtraType::Trailer),
    ];
    let items = db.items();
    for saved in [&heat, &alien, &other].into_iter().chain(&extras) {
        items.save(saved).await.expect("saves");
    }
    let mut counts = items
        .extra_counts(&[heat.id, alien.id])
        .await
        .expect("counts");
    counts.sort_by_key(|count| (count.owner, count.extra_type.as_str()));
    let mut expected = vec![
        ExtraCount {
            owner: heat.id,
            extra_type: ExtraType::Featurette,
            count: 1,
        },
        ExtraCount {
            owner: heat.id,
            extra_type: ExtraType::Trailer,
            count: 2,
        },
        ExtraCount {
            owner: alien.id,
            extra_type: ExtraType::Short,
            count: 1,
        },
    ];
    expected.sort_by_key(|count| (count.owner, count.extra_type.as_str()));
    assert_eq!(counts, expected, "only the owners asked for");
}

#[foxden_test_database::test]
async fn artists_match_names_exactly(pool: PgPool) {
    let db = Database::from_pool(pool).await.expect("migrates");
    let kraftwerk = item(ItemKind::MusicArtist, "/music/Kraftwerk", "Kraftwerk");
    let lower = item(ItemKind::MusicArtist, "/music/kraftwerk", "kraftwerk");
    let album = item(
        ItemKind::MusicAlbum,
        "/music/Kraftwerk/Autobahn",
        "Kraftwerk",
    );
    for saved in [&kraftwerk, &lower, &album] {
        db.items().save(saved).await.expect("saves");
    }
    let found = db
        .items()
        .artists_named(&["Kraftwerk".to_owned(), "Can".to_owned()])
        .await
        .expect("finds");
    let ids: Vec<ItemId> = found.iter().map(|artist| artist.id).collect();
    assert_eq!(ids, [kraftwerk.id], "case matters; albums are not artists");
}

/// A user who played the first of `episodes` two hours ago and the
/// second one an hour ago.
async fn play(pool: &PgPool, episodes: [&Item; 2]) -> Uuid {
    let user = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, username, authentication_provider_id, password_reset_provider_id)
         VALUES ($1, 'erin', 'Default', 'Default')",
    )
    .bind(user)
    .execute(pool)
    .await
    .expect("user");
    for (hours, episode) in [2_i32, 1].into_iter().zip(episodes) {
        sqlx::query(
            "INSERT INTO user_data (user_id, data_key, played, last_played_date)
             VALUES ($1, $2, true, now() - make_interval(hours => $3))",
        )
        .bind(user)
        .bind(&episode.user_data_key)
        .bind(hours)
        .execute(pool)
        .await
        .expect("user data");
    }
    user
}

#[foxden_test_database::test]
async fn recently_played_series_under_libraries_and_folders(pool: PgPool) {
    let db = Database::from_pool(pool.clone()).await.expect("migrates");
    let mut shows = item(ItemKind::CollectionFolder, "/shows", "Shows");
    shows.links.top_parent_id = Some(shows.id);
    let mut other = item(ItemKind::CollectionFolder, "/other", "Other");
    other.links.top_parent_id = Some(other.id);
    let mut series = Vec::new();
    let mut episodes = Vec::new();
    for name in ["Andor", "Severance"] {
        let mut show = item(ItemKind::Series, &format!("/shows/{name}"), name);
        show.links.parent_id = Some(shows.id);
        show.links.top_parent_id = Some(shows.id);
        let path = format!("/shows/{name}/S01E01.mkv");
        let mut episode = item(ItemKind::Episode, &path, "Pilot");
        episode.links.parent_id = Some(show.id);
        episode.links.series_id = Some(show.id);
        episode.links.top_parent_id = Some(shows.id);
        series.push(show);
        episodes.push(episode);
    }
    for saved in [&shows, &other].into_iter().chain(&series).chain(&episodes) {
        db.items().save(saved).await.expect("saves");
    }
    for (show, episode) in series.iter().zip(&episodes) {
        let items = db.items();
        items
            .set_ancestors(show.id, &[shows.id])
            .await
            .expect("ancestors");
        let ancestors = [show.id, shows.id];
        items
            .set_ancestors(episode.id, &ancestors)
            .await
            .expect("ancestors");
    }
    for library in [&shows, &other] {
        let row = foxden_core::Library {
            id: library.id,
            name: library.names.name.clone(),
            library_type: None,
            options: LibraryOptions::default(),
        };
        assert!(db.libraries().insert(&row).await.expect("inserts"), "new");
    }
    // Andor played first, Severance after.
    let user = play(&pool, [&episodes[0], &episodes[1]]).await;
    let found = |ancestors: Vec<ItemId>| {
        let db = db.clone();
        async move {
            db.items()
                .recently_played_series(user, &ancestors, None)
                .await
                .expect("query runs")
        }
    };
    let newest_first = [series[1].id, series[0].id];
    // Libraries only: by the episodes' library column.
    assert_eq!(found(vec![shows.id]).await, newest_first);
    assert_eq!(found(vec![shows.id, other.id]).await, newest_first);
    assert!(found(vec![other.id]).await.is_empty(), "another library");
    // A folder that is no library: through the episodes' ancestors.
    assert_eq!(found(vec![series[0].id]).await, [series[0].id]);
    assert_eq!(found(vec![series[0].id, shows.id]).await, newest_first);
}
