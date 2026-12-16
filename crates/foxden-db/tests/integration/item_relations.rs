//! `ItemRepository::extra_counts` and `artists_named`.

use foxden_core::ExtraType;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::PathCase;
use foxden_db::Database;
use foxden_db::ExtraCount;
use sqlx::PgPool;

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
