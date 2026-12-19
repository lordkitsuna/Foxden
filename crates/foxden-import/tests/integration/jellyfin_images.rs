//! P18.4c: item images in their stored order; pictures in Jellyfin's own
//! folders copied into ours, artwork beside the media and remote images
//! left where they are.

use std::path::Path;

use foxden_core::ImageSource;
use foxden_core::ImageType;
use foxden_db::Database;
use foxden_import::ImportTarget;
use foxden_import::JellyfinImport;
use foxden_import::JellyfinSource;
use foxden_import::PathMapping;
use foxden_import::SourceOptions;
use rusqlite::Connection;
use sqlx::PgPool;
use uuid::Uuid;
use uuid::uuid;

use crate::common;

const HEAT: Uuid = uuid!("E1245117-2622-A2DD-E24D-629C942B1433");
const SERIES: Uuid = uuid!("6F3B840F-1351-6D47-A058-1815D69A855A");

/// The installation at `program_data` imported into `database`, with
/// `folder` as this server's program data folder.
async fn import(database: &Database, program_data: &Path, folder: &Path) -> JellyfinImport {
    import_with_media(
        database,
        program_data,
        folder,
        &common::fixture().join("media"),
    )
    .await
}

/// [`import`] with Jellyfin's `/media` found at `media`.
async fn import_with_media(
    database: &Database,
    program_data: &Path,
    folder: &Path,
    media: &Path,
) -> JellyfinImport {
    let source = JellyfinSource::open(&SourceOptions {
        program_data: program_data.to_owned(),
        config_dir: None,
        mappings: vec![PathMapping {
            from: "/media".to_owned(),
            to: media.to_owned(),
        }],
    })
    .expect("the installation opens");
    let config_dir = folder.join("config");
    let target = ImportTarget {
        data_dir: folder,
        config_dir: &config_dir,
        trickplay_dir: &foxden_core::TrickplayStore::default_root(
            &foxden_core::ServerPaths::internal_data_dir_of(folder),
        ),
    };
    let import = JellyfinImport::read(&source, &target).expect("reads");
    import.write(database).await.expect("writes");
    import
}

#[foxden_test_database::test]
async fn metadata_images_are_copied_into_ours(pool: PgPool) {
    let database = Database::from_pool(pool).await.expect("migrates");
    let folder = tempfile::tempdir().expect("a folder");
    let import = import(&database, &common::program_data(), folder.path()).await;
    assert!(import.notes().is_empty(), "{:?}", import.notes());
    for id in [HEAT, SERIES] {
        let item = database
            .items()
            .get(common::ours(&import, id))
            .await
            .expect("reads")
            .expect("imported");
        assert_eq!(item.images.len(), 1, "{}", item.names.name);
        let image = &item.images[0];
        assert_eq!(image.kind, ImageType::Primary);
        assert_eq!(image.source, ImageSource::Uploaded, "scans leave it alone");
        let path = Path::new(&image.path);
        assert!(
            path.starts_with(folder.path().join("metadata/library")),
            "{path:?}"
        );
        assert!(path.is_file(), "the file was copied: {path:?}");
        assert!(image.blurhash.is_some());
    }
    let heat = database
        .items()
        .get(common::ours(&import, HEAT))
        .await
        .expect("reads")
        .expect("imported");
    assert_eq!((heat.images[0].width, heat.images[0].height), (160, 90));
}

#[foxden_test_database::test]
async fn folder_artwork_and_remote_images_stay(pool: PgPool) {
    let database = Database::from_pool(pool).await.expect("migrates");
    let installation = tempfile::tempdir().expect("a folder");
    let program_data = common::copy_program_data(installation.path());
    let connection = Connection::open(program_data.join("data/jellyfin.db")).expect("opens");
    let heat = "E1245117-2622-A2DD-E24D-629C942B1433";
    connection
        .execute(
            "INSERT INTO BaseItemImageInfos (Id, ItemId, Path, ImageType, DateModified, Width, Height)
             VALUES ('0A000000-0000-0000-0000-000000000001', ?1,
                     '/media/movies/Heat (1995)/backdrop.jpg', 2, '2026-12-09 21:40:00', 1920, 1080),
                    ('0A000000-0000-0000-0000-000000000002', ?1,
                     'https://image.example/heat-logo.png', 4, '2026-12-09 21:40:00', 0, 0),
                    ('0A000000-0000-0000-0000-000000000003', ?1,
                     '/media/movies/Heat (1995)/fanart.jpg', 2, '2026-12-09 21:40:00', 1920, 1080)",
            [heat],
        )
        .expect("adds images");
    drop(connection);
    let folder = tempfile::tempdir().expect("a folder");
    let import = import(&database, &program_data, folder.path()).await;
    let item = database
        .items()
        .get(common::ours(&import, HEAT))
        .await
        .expect("reads")
        .expect("imported");
    let sources_of = |kind: ImageType| -> Vec<ImageSource> {
        item.images
            .iter()
            .filter(|image| image.kind == kind)
            .map(|image| image.source)
            .collect()
    };
    assert_eq!(sources_of(ImageType::Primary), [ImageSource::Uploaded]);
    assert_eq!(sources_of(ImageType::Logo), [ImageSource::Nfo]);
    let backdrops: Vec<&Path> = item
        .images
        .iter()
        .filter(|image| image.kind == ImageType::Backdrop)
        .map(|image| Path::new(&image.path))
        .collect();
    let movie = common::fixture().join("media/movies/Heat (1995)");
    assert_eq!(
        backdrops,
        [movie.join("backdrop.jpg"), movie.join("fanart.jpg")],
        "backdrops keep their stored order, beside the media"
    );
    assert_eq!(sources_of(ImageType::Backdrop), [ImageSource::Folder; 2]);
    let logo = item
        .images
        .iter()
        .find(|image| image.kind == ImageType::Logo)
        .expect("the logo");
    assert_eq!(logo.path, "https://image.example/heat-logo.png");
}

/// A stored path that climbs out of Jellyfin's folders with `..` is not
/// one of its own files, and is never copied into ours.
#[foxden_test_database::test]
async fn paths_climbing_out_are_not_copied(pool: PgPool) {
    let database = Database::from_pool(pool).await.expect("migrates");
    let installation = tempfile::tempdir().expect("a folder");
    let program_data = common::copy_program_data(installation.path());
    std::fs::write(installation.path().join("secret.jpg"), "secret").expect("a file");
    let connection = Connection::open(program_data.join("data/jellyfin.db")).expect("opens");
    connection
        .execute(
            "INSERT INTO BaseItemImageInfos (Id, ItemId, Path, ImageType, DateModified, Width, Height)
             VALUES ('0A000000-0000-0000-0000-000000000009', ?1,
                     '/config/metadata/../../secret.jpg', 2, '2026-12-09 21:40:00', 1, 1)",
            ["E1245117-2622-A2DD-E24D-629C942B1433"],
        )
        .expect("adds an image");
    connection
        .execute("UPDATE ImageInfos SET Path = '/config/../secret.jpg'", [])
        .expect("points profile images out");
    drop(connection);
    let folder = tempfile::tempdir().expect("a folder");
    let import = import(&database, &program_data, folder.path()).await;
    let mut pending = vec![folder.path().to_owned()];
    while let Some(next) = pending.pop() {
        for entry in std::fs::read_dir(&next).expect("lists").flatten() {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
            } else {
                assert_ne!(
                    std::fs::read(&path).expect("reads"),
                    b"secret",
                    "{} was copied from outside",
                    path.display()
                );
            }
        }
    }
    drop(import);
}

#[foxden_test_database::test]
async fn trickplay_sheets_follow_the_item(pool: PgPool) {
    let database = Database::from_pool(pool).await.expect("migrates");
    let installation = tempfile::tempdir().expect("a folder");
    let program_data = common::copy_program_data(installation.path());
    let connection = Connection::open(program_data.join("data/jellyfin.db")).expect("opens");
    connection
        .execute(
            "INSERT INTO TrickplayInfos
                 (ItemId, Width, Height, TileWidth, TileHeight, ThumbnailCount, Interval, Bandwidth)
             VALUES (?1, 320, 134, 10, 10, 105, 10000, 13457),
                    (?1, 640, 268, 10, 10, 105, 10000, 40000)",
            ["E1245117-2622-A2DD-E24D-629C942B1433"],
        )
        .expect("adds trickplay sets");
    drop(connection);
    // Only the 320 set has sheets in the data folder.
    let sheets =
        program_data.join("data/trickplay/e1/e1245117-2622-a2dd-e24d-629c942b1433/320 - 10x10");
    std::fs::create_dir_all(&sheets).expect("a folder");
    for name in ["0.jpg", "1.jpg"] {
        std::fs::write(sheets.join(name), name).expect("a sheet");
    }
    // The 640 set beside the media (`SaveTrickplayWithMedia`).
    let media = common::copy_media(installation.path());
    let beside = media.join("movies/Heat (1995)/Heat (1995).trickplay/640 - 10x10");
    std::fs::create_dir_all(&beside).expect("a folder beside the media");
    std::fs::write(beside.join("0.jpg"), "beside").expect("a sheet");
    let folder = tempfile::tempdir().expect("a folder");
    let import = import_with_media(&database, &program_data, folder.path(), &media).await;
    let heat = common::ours(&import, HEAT);
    assert_ne!(heat.as_uuid(), HEAT, "the media moved, so the id did");
    let ours = foxden_core::trickplay_item_dir(&folder.path().join("data").join("trickplay"), heat);
    for name in ["0.jpg", "1.jpg"] {
        assert_eq!(
            std::fs::read_to_string(ours.join("320 - 10x10").join(name)).expect("copied"),
            name
        );
    }
    assert_eq!(
        std::fs::read_to_string(ours.join("640 - 10x10").join("0.jpg")).expect("copied"),
        "beside",
        "the set beside the media is copied into the server's folder"
    );
    assert!(beside.join("0.jpg").is_file(), "and left where it was");
    let sets = database.trickplay().of_items(&[heat]).await.expect("reads");
    let widths: Vec<i32> = sets.iter().map(|set| set.width).collect();
    assert_eq!(widths, [320, 640]);
    assert_eq!((sets[0].height, sets[0].bandwidth), (134, 13457));
    assert!(
        !import
            .notes()
            .iter()
            .any(|note| note.contains("trickplay sets have no sheets")),
        "every set was found: {:?}",
        import.notes()
    );
}

#[foxden_test_database::test]
async fn chapter_pictures_follow_the_item(pool: PgPool) {
    let database = Database::from_pool(pool).await.expect("migrates");
    let installation = tempfile::tempdir().expect("a folder");
    let program_data = common::copy_program_data(installation.path());
    let connection = Connection::open(program_data.join("data/jellyfin.db")).expect("opens");
    let jellyfin_folder = "/config/metadata/library/e1/e12451172622a2dde24d629c942b1433/chapters";
    connection
        .execute(
            "UPDATE Chapters SET ImagePath = CASE ChapterIndex
                         WHEN 0 THEN ?2 || '/638000000000000000_0.jpg'
                         ELSE '/media/movies/Heat (1995)/poster.jpg' END,
                     ImageDateModified = '2026-12-09 21:40:00'
             WHERE ItemId = ?1",
            ["E1245117-2622-A2DD-E24D-629C942B1433", jellyfin_folder],
        )
        .expect("adds chapter pictures");
    drop(connection);
    // Only the first chapter's picture is on disk; the second row names a
    // file outside Jellyfin's folders, which is not copied.
    let pictures =
        program_data.join("metadata/library/e1/e12451172622a2dde24d629c942b1433/chapters");
    std::fs::create_dir_all(&pictures).expect("a folder");
    std::fs::write(pictures.join("638000000000000000_0.jpg"), "picture").expect("a picture");
    let folder = tempfile::tempdir().expect("a folder");
    let import = import(&database, &program_data, folder.path()).await;
    let heat = common::ours(&import, HEAT);
    let media = database.items().media_of(&[heat]).await.expect("reads");
    let images: Vec<Option<&foxden_core::ChapterImage>> = media[&heat]
        .chapters
        .iter()
        .map(|chapter| chapter.image.as_ref())
        .collect();
    let ours = foxden_core::ServerPaths::chapter_images_dir(&folder.path().join("metadata"), heat)
        .join("638000000000000000_0.jpg");
    let first = images[0].expect("imported");
    assert_eq!(
        Path::new(&first.path),
        ours,
        "in our item's chapters folder"
    );
    assert_eq!(
        first.date_modified.to_rfc3339(),
        "2026-12-09T21:40:00+00:00"
    );
    assert_eq!(std::fs::read_to_string(&ours).expect("copied"), "picture");
    assert!(
        images[1].is_none(),
        "a picture outside Jellyfin's folders is left"
    );
    assert!(
        import.notes().iter().any(|note| note
            == "chapter images missing from Jellyfin's folders: 1 \
                                 (taken again where the library extracts them)"),
        "{:?}",
        import.notes()
    );
}
