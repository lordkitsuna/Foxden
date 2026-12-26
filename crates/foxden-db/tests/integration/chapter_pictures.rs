//! The videos the chapter pictures task refreshes
//! (`ChapterPictureRepository::videos_to_refresh`): pictures missing or
//! named for an older file where the library extracts, links to drop
//! where it does not.

use chrono::DateTime;
use foxden_core::Chapter;
use foxden_core::ChapterImage;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::MediaType;
use foxden_core::PathCase;
use foxden_db::Database;
use foxden_db::ItemMedia;
use sqlx::PgPool;

const SECOND: i64 = 10_000_000;

fn library(path: &str) -> Item {
    let id = ItemId::from_key(
        ItemKind::CollectionFolder,
        path,
        "/config",
        PathCase::Sensitive,
    )
    .expect("a type");
    let mut item = Item::new(id, ItemKind::CollectionFolder, path);
    item.path = Some(path.to_owned());
    item
}

fn video(library: &Item, path: &str) -> Item {
    let id =
        ItemId::from_key(ItemKind::Movie, path, "/config", PathCase::Sensitive).expect("a type");
    let mut item = Item::new(id, ItemKind::Movie, path);
    item.path = Some(path.to_owned());
    item.is_folder = false;
    item.media_type = Some(MediaType::Video);
    item.links.top_parent_id = Some(library.id);
    item.links.parent_id = Some(library.id);
    item.run_time_ticks = Some(60 * SECOND);
    // Whole seconds: the database keeps microseconds.
    item.dates.date_modified = DateTime::from_timestamp(1_700_000_000, 0).expect("a time");
    item
}

/// Chapters at `starts`; those in `pictured` linked to a picture named
/// for `video`'s file as it is, or for an older one when `stale`.
fn chapters(video: &Item, starts: &[i64], pictured: usize, stale: bool) -> Vec<Chapter> {
    let mut ticks = foxden_core::dotnet_date::ticks(video.dates.date_modified);
    if stale {
        ticks -= SECOND;
    }
    let mut chapters = Vec::new();
    for (index, &start) in starts.iter().enumerate() {
        let image = (index < pictured).then(|| ChapterImage {
            path: format!(
                "/config/metadata/library/ab/{}/chapters/{ticks}_{start}.JPG",
                video.id
            ),
            date_modified: video.dates.date_modified,
        });
        chapters.push(Chapter {
            start_position_ticks: start,
            name: None,
            image,
        });
    }
    chapters
}

#[foxden_test_database::test]
async fn only_videos_with_chapter_work_are_listed(pool: PgPool) {
    let database = Database::from_pool(pool).await.expect("migrations apply");
    let movies = library("/movies");
    let shows = library("/shows");
    let lacking = video(&movies, "/movies/Lacking.mkv");
    let done = video(&movies, "/movies/Done.mkv");
    let stale = video(&movies, "/movies/Stale.mkv");
    let past_end = video(&movies, "/movies/PastEnd.mkv");
    let shortcut = video(&movies, "/movies/Remote.strm");
    let linked_elsewhere = video(&shows, "/shows/Linked.mkv");
    let bare_elsewhere = video(&shows, "/shows/Bare.mkv");
    let items = database.items();
    for item in [
        &movies,
        &shows,
        &lacking,
        &done,
        &stale,
        &past_end,
        &shortcut,
        &linked_elsewhere,
        &bare_elsewhere,
    ] {
        items.save(item).await.expect("saves");
    }
    let starts = [0, 20 * SECOND];
    let media = [
        (&lacking, chapters(&lacking, &starts, 1, false)),
        (&done, chapters(&done, &starts, 2, false)),
        (&stale, chapters(&stale, &starts, 2, true)),
        // The second chapter starts past the run time: it gets none.
        (&past_end, chapters(&past_end, &[0, 90 * SECOND], 1, false)),
        (&shortcut, chapters(&shortcut, &starts, 0, false)),
        (
            &linked_elsewhere,
            chapters(&linked_elsewhere, &starts, 1, false),
        ),
        (
            &bare_elsewhere,
            chapters(&bare_elsewhere, &starts, 0, false),
        ),
    ];
    let mut rows = Vec::new();
    for (item, chapters) in media {
        rows.push(ItemMedia {
            chapters,
            ..ItemMedia::new(item.id)
        });
    }
    let refs: Vec<&ItemMedia> = rows.iter().collect();
    items.save_media(&refs).await.expect("chapters");

    let found = database
        .chapter_pictures()
        .videos_to_refresh(&[movies.id])
        .await
        .expect("lists");
    let mut ids: Vec<ItemId> = found.iter().map(|video| video.id).collect();
    ids.sort_by_key(|id| id.as_uuid());
    let mut expected = vec![lacking.id, stale.id, linked_elsewhere.id];
    expected.sort_by_key(|id| id.as_uuid());
    assert_eq!(
        ids, expected,
        "a missing picture, an old file's picture, a link to drop"
    );
    let lacking_row = found
        .iter()
        .find(|video| video.id == lacking.id)
        .expect("listed");
    assert_eq!(lacking_row.path, "/movies/Lacking.mkv");
}
