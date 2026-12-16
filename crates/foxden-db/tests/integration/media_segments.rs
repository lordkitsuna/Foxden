//! Stored segments and the analysed episodes (`MediaSegmentRepository`,
//! ADR 0031).

use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::PathCase;
use foxden_core::SegmentKind;
use foxden_db::Database;
use foxden_db::StoredSegment;
use sqlx::PgPool;
use uuid::Uuid;

fn item(kind: ItemKind, path: &str, name: &str) -> Item {
    let id = ItemId::from_key(kind, path, "/config", PathCase::Sensitive).expect("a type");
    let mut item = Item::new(id, kind, name);
    item.path = Some(path.to_owned());
    item
}

fn episode(season: &Item, path: &str, number: i32) -> Item {
    let mut episode = item(ItemKind::Episode, path, &format!("E{number}"));
    episode.links.season_id = Some(season.id);
    episode.links.parent_id = Some(season.id);
    episode.index_number = Some(number);
    episode
}

fn segment(item: ItemId, kind: SegmentKind, start: i64, provider: &str) -> StoredSegment {
    StoredSegment {
        id: Uuid::from_u128(u128::try_from(start).expect("positive") + 1),
        item_id: item,
        kind,
        start_ticks: start,
        end_ticks: start + 300_000_000,
        provider_id: provider.to_owned(),
    }
}

#[foxden_test_database::test]
async fn segments_are_replaced_per_provider(pool: PgPool) {
    let database = Database::from_pool(pool).await.expect("migrations apply");
    let heat = item(ItemKind::Movie, "/movies/Heat.mkv", "Heat");
    database.items().save(&heat).await.unwrap();
    let segments = database.media_segments();
    let chapters = [segment(heat.id, SegmentKind::Intro, 0, "Chapter Names")];
    assert!(
        segments
            .replace(heat.id, "Chapter Names", &chapters)
            .await
            .unwrap()
    );
    let audio = [
        segment(heat.id, SegmentKind::Outro, 900, "Audio Fingerprint"),
        segment(heat.id, SegmentKind::Intro, 100, "Audio Fingerprint"),
    ];
    assert!(
        segments
            .replace(heat.id, "Audio Fingerprint", &audio)
            .await
            .unwrap()
    );
    assert!(
        !segments
            .replace(heat.id, "Audio Fingerprint", &audio)
            .await
            .unwrap(),
        "the same rows are left alone"
    );
    let stored = segments.of_item(heat.id).await.unwrap();
    let starts: Vec<(i64, &str)> = stored
        .iter()
        .map(|segment| (segment.start_ticks, segment.provider_id.as_str()))
        .collect();
    assert_eq!(
        starts,
        [
            (0, "Chapter Names"),
            (100, "Audio Fingerprint"),
            (900, "Audio Fingerprint")
        ]
    );
    assert!(
        segments
            .replace(heat.id, "Audio Fingerprint", &[])
            .await
            .unwrap()
    );
    assert_eq!(
        segments.of_item(heat.id).await.unwrap(),
        chapters,
        "the other provider's rows stay"
    );
}

#[foxden_test_database::test]
async fn episodes_with_files_and_their_analysis(pool: PgPool) {
    let database = Database::from_pool(pool).await.expect("migrations apply");
    let season = item(ItemKind::Season, "/tv/Show/Season 1", "Season 1");
    let second = episode(&season, "/tv/Show/Season 1/E2.mkv", 2);
    let first = episode(&season, "/tv/Show/Season 1/E1.mkv", 1);
    let mut missing = episode(&season, "/tv/Show/Season 1/E3.mkv", 3);
    missing.is_virtual = true;
    let mut extra = episode(&season, "/tv/Show/Season 1/E1-behindthescenes.mkv", 9);
    extra.links.owner_id = Some(first.id);
    let items = database.items();
    for saved in [&season, &second, &first, &missing, &extra] {
        items.save(saved).await.unwrap();
    }
    let segments = database.media_segments();
    let episodes = segments.season_episodes().await.unwrap();
    let ids: Vec<ItemId> = episodes.iter().map(|episode| episode.id).collect();
    assert_eq!(ids, [first.id, second.id], "files only, in episode order");
    assert!(segments.analysed().await.unwrap().is_empty());
    segments.mark_analysed(&episodes).await.unwrap();
    let analysed = segments.analysed().await.unwrap();
    assert_eq!(analysed.get(&first.id), Some(&episodes[0].date_modified));
    assert_eq!(analysed.len(), 2);
    items.delete(first.id).await.unwrap();
    assert_eq!(
        segments.analysed().await.unwrap().len(),
        1,
        "deleted with the item"
    );
}
