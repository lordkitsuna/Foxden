//! P18.4b: streams, chapters, attachments, keyframes, segments and
//! trickplay infos imported, and file facts recorded as a scan records
//! them.

use std::fs;
use std::path::Path;

use foxden_core::MediaStreamType;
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
const SINTEL: Uuid = uuid!("4D9BAE7B-A369-F704-2226-5CC2C7634E95");

fn source(program_data: &Path) -> JellyfinSource {
    JellyfinSource::open(&SourceOptions {
        program_data: program_data.to_owned(),
        config_dir: None,
        mappings: vec![PathMapping {
            from: "/media".to_owned(),
            to: common::fixture().join("media"),
        }],
    })
    .expect("the installation opens")
}

async fn import(database: &Database, program_data: &Path, folder: &Path) -> JellyfinImport {
    let config_dir = folder.join("config");
    let target = ImportTarget {
        data_dir: folder,
        config_dir: &config_dir,
        trickplay_dir: &foxden_core::TrickplayStore::default_root(
            &foxden_core::ServerPaths::internal_data_dir_of(folder),
        ),
    };
    let import = JellyfinImport::read(&source(program_data), &target).expect("reads");
    import.write(database).await.expect("writes");
    import
}

#[foxden_test_database::test]
async fn streams_chapters_and_attachments_are_kept(pool: PgPool) {
    let database = Database::from_pool(pool).await.expect("migrates");
    let folder = tempfile::tempdir().expect("a folder");
    let import = import(&database, &common::program_data(), folder.path()).await;
    let ids = [common::ours(&import, HEAT), common::ours(&import, SINTEL)];
    let media = database.items().media_of(&ids).await.expect("reads");
    let heat = media.get(&ids[0]).expect("Heat's media");
    assert_eq!(heat.streams.len(), 4);
    let languages: Vec<Option<&str>> = heat
        .streams
        .iter()
        .filter(|stream| stream.kind == MediaStreamType::Subtitle)
        .map(|stream| stream.language.as_deref())
        .collect();
    assert_eq!(languages, [Some("eng"), Some("spa")]);
    assert_eq!(heat.chapters.len(), 2);
    let attachments: Vec<Option<&str>> = heat
        .attachments
        .iter()
        .map(|attachment| attachment.file_name.as_deref())
        .collect();
    assert_eq!(attachments, [Some("note.txt")]);
    let sintel = media.get(&ids[1]).expect("Sintel's media");
    let external = sintel
        .streams
        .iter()
        .find(|stream| stream.is_external)
        .expect("the sidecar subtitle");
    let sidecar = common::fixture().join("media/movies/Sintel (2010)/Sintel (2010).en.srt");
    assert_eq!(
        external.path.as_deref().map(Path::new),
        Some(sidecar.as_path())
    );
}

/// `IsHearingImpaired` is nullable since `FixMediaStreams2`; Jellyfin
/// reads null as false, and so does the import.
#[foxden_test_database::test]
async fn streams_without_a_hearing_impaired_flag_are_kept(pool: PgPool) {
    let database = Database::from_pool(pool).await.expect("migrates");
    let installation = tempfile::tempdir().expect("a folder");
    let program_data = common::copy_program_data(installation.path());
    let connection = Connection::open(program_data.join("data/jellyfin.db")).expect("opens");
    connection
        .execute("UPDATE MediaStreamInfos SET IsHearingImpaired = NULL", [])
        .expect("clears the flag");
    drop(connection);
    let folder = tempfile::tempdir().expect("a folder");
    let import = import(&database, &program_data, folder.path()).await;
    let id = common::ours(&import, HEAT);
    let media = database.items().media_of(&[id]).await.expect("reads");
    let heat = media.get(&id).expect("Heat's media");
    assert_eq!(heat.streams.len(), 4);
    assert!(
        heat.streams
            .iter()
            .all(|stream| !stream.flags.is_hearing_impaired)
    );
}

/// A scan reuses stored facts when size, modification time and sidecars
/// match, so the import records them as a scan does.
#[foxden_test_database::test]
async fn file_facts_match_the_files(pool: PgPool) {
    let database = Database::from_pool(pool).await.expect("migrates");
    let folder = tempfile::tempdir().expect("a folder");
    let import = import(&database, &common::program_data(), folder.path()).await;
    let mut files = 0;
    for item in import.items() {
        let (Some(file), Some(path)) = (&item.file, &item.path) else {
            continue;
        };
        let length = fs::metadata(path).expect("the file exists").len();
        assert_eq!(file.size, i64::try_from(length).ok(), "{path}");
        files += 1;
    }
    assert_eq!(files, 9, "movies, episodes and tracks");
    let sintel = import
        .items()
        .iter()
        .find(|item| item.id == common::ours(&import, SINTEL))
        .and_then(|item| item.file.as_ref())
        .expect("Sintel's file");
    let sidecar = common::fixture().join("media/movies/Sintel (2010)/Sintel (2010).en.srt");
    assert_eq!(sintel.sidecar_files, [sidecar.to_string_lossy()]);
    assert!(sintel.has_subtitles);
}

#[foxden_test_database::test]
async fn keyframes_segments_and_trickplay_are_kept(pool: PgPool) {
    let database = Database::from_pool(pool).await.expect("migrates");
    let installation = tempfile::tempdir().expect("a folder");
    let program_data = common::copy_program_data(installation.path());
    let connection = Connection::open(program_data.join("data/jellyfin.db")).expect("opens");
    let heat = "E1245117-2622-A2DD-E24D-629C942B1433";
    connection
        .execute(
            "INSERT INTO KeyframeData (ItemId, TotalDuration, KeyframeTicks) VALUES (?1, 50000000, '[0,20000000,40000000]')",
            [heat],
        )
        .expect("adds keyframes");
    connection
        .execute(
            "INSERT INTO MediaSegments (Id, ItemId, Type, StartTicks, EndTicks, SegmentProviderId)
             VALUES ('5A1B2C3D-0000-0000-0000-000000000001', ?1, 5, 0, 10000000, 'intro-skipper')",
            [heat],
        )
        .expect("adds a segment");
    connection
        .execute(
            "INSERT INTO TrickplayInfos (ItemId, Width, Height, TileWidth, TileHeight, ThumbnailCount, Interval, Bandwidth)
             VALUES (?1, 320, 180, 10, 10, 5, 10000, 1000)",
            [heat],
        )
        .expect("adds trickplay");
    drop(connection);
    let folder = tempfile::tempdir().expect("a folder");
    let import = import(&database, &program_data, folder.path()).await;
    let id = common::ours(&import, HEAT);
    let keyframes = database
        .items()
        .keyframes_of(id)
        .await
        .expect("reads")
        .expect("stored");
    assert_eq!(keyframes.total_duration_ticks, 50_000_000);
    assert_eq!(keyframes.keyframe_ticks, [0, 20_000_000, 40_000_000]);
    let segments = database.media_segments().of_item(id).await.expect("reads");
    assert_eq!(segments.len(), 1);
    assert_eq!(segments[0].provider_id, "intro-skipper");
    assert_eq!(segments[0].end_ticks, 10_000_000);
    let trickplay: i64 =
        sqlx::query_scalar("SELECT count(*) FROM trickplay_infos WHERE item_id = $1")
            .bind(id.as_uuid())
            .fetch_one(database.pool())
            .await
            .expect("counts");
    assert_eq!(trickplay, 1);
}
