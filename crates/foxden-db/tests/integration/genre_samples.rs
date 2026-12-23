//! `ItemRepository::genre_samples`: each genre's first items, as the
//! query for that genre alone finds them.

use foxden_core::ImageType;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemImage;
use foxden_core::ItemKind;
use foxden_core::PathCase;
use foxden_db::Database;
use foxden_db::ItemQuery;
use foxden_db::ItemSortField;
use foxden_db::SortDirection;
use foxden_db::SortSpec;
use foxden_db::TotalCount;
use foxden_db::ValueFilters;
use sqlx::PgPool;

fn new_item(kind: ItemKind, path: &str, name: &str) -> Item {
    let id = ItemId::from_key(kind, path, "/config", PathCase::Sensitive).expect("kind has a type");
    let mut item = Item::new(id, kind, name);
    item.path = Some(path.to_owned());
    item.names.sort_name = name.to_lowercase();
    item
}

/// The scan's query for a genre's collage, without the genre.
fn collage_query() -> ItemQuery {
    ItemQuery {
        include_kinds: vec![ItemKind::Movie, ItemKind::Series],
        image_types: vec![ImageType::Primary],
        is_virtual: Some(false),
        sort: vec![SortSpec {
            field: ItemSortField::SortName,
            direction: SortDirection::Ascending,
        }],
        total_count: TotalCount::Skip,
        ..ItemQuery::default()
    }
}

#[foxden_test_database::test]
async fn each_genre_gets_what_its_own_query_finds(pool: PgPool) {
    let db = Database::from_pool(pool).await.expect("migrates");
    let mut library = new_item(ItemKind::CollectionFolder, "/films", "Films");
    library.links.top_parent_id = Some(library.id);
    db.items().save(&library).await.expect("saves");
    let genre_names = ["Crime", "Drama", "Comédie", "Western"];
    let mut genres = Vec::new();
    for name in genre_names {
        let genre = new_item(
            ItemKind::Genre,
            &format!("/config/metadata/Genre/{name}"),
            // Matched by clean name, whatever the case.
            &name.to_uppercase(),
        );
        db.items().save(&genre).await.expect("saves");
        genres.push(genre.id);
    }
    // Films with one to three genres; every fourth without a poster, one
    // a virtual item, one an episode (not in the collage's kinds).
    for number in 0..24_u32 {
        let name = format!("Film {:02}", (number * 7) % 24);
        let mut film = new_item(ItemKind::Movie, &format!("/films/{name}.mkv"), &name);
        film.links.parent_id = Some(library.id);
        film.links.top_parent_id = Some(library.id);
        let index = usize::try_from(number).expect("small");
        film.values.genres = vec![genre_names[index % 3].to_lowercase()];
        if number % 2 == 0 {
            film.values.genres.push("DRAMA".to_owned());
        }
        if number % 5 == 0 {
            film.values.genres.push("comedie".to_owned());
        }
        if number % 4 != 0 {
            film.images.push(ItemImage::new(
                ImageType::Primary,
                format!("/films/{name}.jpg"),
                None,
            ));
        }
        if number == 4 {
            film.is_virtual = true;
        }
        if number == 8 {
            film.kind = ItemKind::Episode;
        }
        db.items().save(&film).await.expect("saves");
        db.items()
            .save_images(&film)
            .await
            .expect("saves its images");
    }
    let samples = db
        .items()
        .genre_samples(&collage_query(), &genres, 4)
        .await
        .expect("query runs");
    for (genre, name) in genres.iter().zip(genre_names) {
        let alone = ItemQuery {
            values: ValueFilters {
                genre_ids: vec![*genre],
                ..ValueFilters::default()
            },
            limit: Some(4),
            ..collage_query()
        };
        let expected: Vec<ItemId> = db
            .items()
            .query(&alone)
            .await
            .expect("query runs")
            .items
            .iter()
            .map(|item| item.id)
            .collect();
        let found: Vec<ItemId> = samples
            .get(genre)
            .map(|items| items.iter().map(|item| item.id).collect())
            .unwrap_or_default();
        assert_eq!(found, expected, "{name}");
        if name == "Western" {
            assert!(found.is_empty(), "a genre nothing holds is left out");
        } else {
            assert_eq!(found.len(), 4, "{name} has enough films");
        }
    }
}
