//! `scan_library` end to end against a database.

use std::fs;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;
use std::time::SystemTime;

use chrono::Utc;
use foxden_core::ImageSource;
use foxden_core::ImageType;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::Library;
use foxden_core::LibraryOptions;
use foxden_core::LibraryType;
use foxden_core::MediaPathInfo;
use foxden_core::MediaStream;
use foxden_core::MediaStreamType;
use foxden_core::MediaType;
use foxden_core::MetadataRefreshMode;
use foxden_core::PathCase;
use foxden_core::RefreshOptions;
use foxden_core::ServerPaths;
use foxden_core::TrickplayInfo;
use foxden_core::TrickplayStore;
use foxden_core::TypeOptions;
use foxden_db::Database;
use foxden_library::IoPermits;
use foxden_library::build::ChapterSettings;
use foxden_library::build::RefreshScope;
use foxden_library::build::SortSettings;
use foxden_library::scan::ScanReport;
use foxden_library::scan::ScanSettings;
use foxden_library::trickplay_placement;
use sqlx::PgPool;
use tempfile::TempDir;

const DATA_DIR: &str = "/var/lib/jellyfin";

struct Fixture {
    database: Database,
    pool: PgPool,
    dir: TempDir,
    library: Library,
    /// The program data folder scans are given.
    data_dir: PathBuf,
}

impl Fixture {
    async fn new(pool: PgPool) -> Self {
        Self::of_type(pool, LibraryType::Movies).await
    }

    /// The fixture's files in a library of `library_type`.
    async fn of_type(pool: PgPool, library_type: LibraryType) -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let media = dir.path().join("movies");
        let video = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/media/h264_aac.mp4");
        for (relative, source) in [
            ("Heat (1995)/Heat (1995).mp4", Some(&video)),
            ("Heat (1995)/trailer.mp4", Some(&video)),
            ("Heat (1995)/movie.nfo", None),
            ("Ronin (1998)/Ronin (1998).mkv", None),
        ] {
            let path = media.join(relative);
            fs::create_dir_all(path.parent().expect("parent")).expect("folder");
            match source {
                Some(source) => fs::copy(source, &path).map(|_| ()).expect("copy"),
                None if relative.ends_with(".nfo") => {
                    fs::write(
                        &path,
                        "<movie><title>Heat</title><mpaa>R</mpaa><uniqueid type=\"tmdb\">949</uniqueid></movie>",
                    )
                    .expect("nfo");
                }
                None => fs::write(&path, "not media").expect("file"),
            }
        }
        let mut options = LibraryOptions::default();
        options
            .path_infos
            .push(MediaPathInfo::new(&media.to_string_lossy()));
        let library = Library {
            id: ItemId::from_uuid(uuid::Uuid::from_u128(7)),
            name: "Movies".to_owned(),
            library_type: Some(library_type),
            options,
        };
        let database = Database::from_pool(pool.clone()).await.expect("database");
        database
            .libraries()
            .insert(&library)
            .await
            .expect("library row");
        Self {
            database,
            pool,
            dir,
            library,
            data_dir: PathBuf::from(DATA_DIR),
        }
    }

    fn media(&self) -> PathBuf {
        self.dir.path().join("movies")
    }

    async fn scan(&self, seconds: i64) -> ScanReport {
        self.refresh(seconds, None).await
    }

    /// `scan` as a metadata refresh of `scope` runs it.
    async fn refresh(&self, seconds: i64, scope: Option<&RefreshScope>) -> ScanReport {
        self.scan_with(seconds, scope, None).await
    }

    /// `scan` limited to the top-level `folders`, as the library
    /// monitor asks for one.
    async fn scan_folders(&self, seconds: i64, folders: &[PathBuf]) -> ScanReport {
        self.scan_with(seconds, None, Some(folders)).await
    }

    async fn scan_with(
        &self,
        seconds: i64,
        scope: Option<&RefreshScope>,
        folders: Option<&[PathBuf]>,
    ) -> ScanReport {
        let scope: Vec<RefreshScope> = scope.into_iter().copied().collect();
        let sort = SortSettings::default();
        let trickplay = trickplay_store(&self.data_dir);
        let settings = ScanSettings {
            data_dir: &self.data_dir,
            cache_dir: &self.dir.path().join("cache"),
            trickplay: &trickplay,
            item_path_case: PathCase::Sensitive,
            person_path_case: PathCase::Insensitive,
            sort: &sort,
            permits: &IoPermits::new(4),
            // After the files were written, as in a real scan.
            now: Utc::now() + chrono::Duration::seconds(seconds),
            metadata_country_code: "US",
            metadata_language: "en",
            chapters: &ChapterSettings::default(),
            probe_hook: None,
            fallback_probe: None,
            local_providers: &local_providers(),
            content_types: &[],
            disabled_image_fetchers: &[],
            disc_folders: true,
            refresh: scope.as_slice(),
            folders,
        };
        let seen = Mutex::new(Vec::new());
        let progress = |share: f64| seen.lock().expect("lock").push(share);
        let report =
            foxden_library::scan::scan_library(&self.database, &self.library, &settings, &progress)
                .await
                .expect("scan");
        assert_eq!(
            seen.lock().expect("lock").last(),
            Some(&100.0),
            "progress ends at 100"
        );
        report
    }

    async fn kinds(&self) -> Vec<String> {
        sqlx::query_scalar("SELECT kind || ' ' || name FROM items ORDER BY kind, name")
            .fetch_all(&self.pool)
            .await
            .expect("items")
    }

    /// The stored item of the file named `name`.
    async fn stored_file(&self, name: &str) -> Item {
        let id: uuid::Uuid = sqlx::query_scalar("SELECT id FROM items WHERE path LIKE $1")
            .bind(format!("%/{name}"))
            .fetch_one(&self.pool)
            .await
            .expect("stored");
        self.database
            .items()
            .get(ItemId::from_uuid(id))
            .await
            .expect("reads")
            .expect("stored")
    }

    /// How many trickplay sets `item` has.
    async fn trickplay_sets(&self, item: ItemId) -> usize {
        self.database
            .trickplay()
            .of_items(&[item])
            .await
            .expect("reads")
            .len()
    }

    /// Every row's version in the tables a scan writes.
    async fn row_versions(&self) -> Vec<String> {
        sqlx::query_scalar(
            "SELECT name || ' ' || version FROM (
                 SELECT 'item ' || id AS name, xmin::text AS version FROM items
                 UNION ALL SELECT 'file ' || item_id, xmin::text FROM item_files
                 UNION ALL SELECT 'ancestor ' || item_id || ancestor_id, xmin::text FROM item_ancestors
                 UNION ALL SELECT 'provider ' || item_id || provider, xmin::text FROM item_provider_ids
                 UNION ALL SELECT 'stream ' || item_id || stream_index, xmin::text FROM media_streams
             ) AS versions ORDER BY 1",
        )
        .fetch_all(&self.pool)
        .await
        .expect("row versions")
    }
}

#[foxden_test_database::test]
async fn a_scan_saves_and_an_unchanged_rescan_writes_nothing(pool: PgPool) {
    let fixture = Fixture::new(pool).await;
    let first = fixture.scan(0).await;
    assert_eq!(first.items, 3 + 2 + 1, "roots, two movies, a trailer");
    assert_eq!(first.files, 3, "two movies and a trailer");
    assert_eq!(first.probed, 2, "Ronin is no media");
    assert_eq!(first.unmatched, 1, "Ronin has no ids");
    assert!(first.rows_written > 0, "saved");
    assert_eq!(first.changes.added.len(), 6, "every item is new");
    assert!(
        first.changes.updated.is_empty() && first.changes.removed.is_empty(),
        "{:?}",
        first.changes
    );
    assert_eq!(
        fixture.kinds().await,
        [
            "AggregateFolder root",
            "CollectionFolder Movies",
            "Movie Heat",
            "Movie Ronin",
            "UserRootFolder Media Folders",
            "Video trailer",
        ],
        "stored items"
    );
    let streams: Vec<String> = sqlx::query_scalar(
        "SELECT items.name || ' ' || stream_type || ' ' || codec FROM media_streams
         JOIN items ON items.id = item_id ORDER BY items.name, stream_index",
    )
    .fetch_all(&fixture.pool)
    .await
    .expect("streams");
    assert_eq!(
        streams,
        [
            "Heat Video h264",
            "Heat Audio aac",
            "Heat Data bin_data",
            "trailer Video h264",
            "trailer Audio aac",
            "trailer Data bin_data",
        ],
        "probed streams are stored; Ronin is no media"
    );
    let keyframes: Vec<String> = sqlx::query_scalar(
        "SELECT items.name || ' ' || array_to_string(keyframe_ticks, ',') FROM item_keyframes
         JOIN items ON items.id = item_id ORDER BY items.name",
    )
    .fetch_all(&fixture.pool)
    .await
    .expect("keyframes");
    assert_eq!(
        keyframes,
        ["Heat 0,10000000", "trailer 0,10000000"],
        "probed keyframes are stored"
    );
    let before = fixture.row_versions().await;
    let second = fixture.scan(100).await;
    let after = fixture.row_versions().await;
    let changed: Vec<&String> = after.iter().filter(|row| !before.contains(row)).collect();
    assert_eq!(
        second.rows_written, 0,
        "unchanged rescan: {second:?}, rows {changed:?}"
    );
    assert_eq!(second.removed, 0, "nothing removed");
    assert_eq!(
        (second.files, second.probed),
        (3, 0),
        "nothing probed again"
    );
    assert!(second.changes.is_empty(), "no change: {:?}", second.changes);
    assert_eq!(after, before, "no row rewritten");
}

/// Holds a share lock on every row of every table until the transaction
/// ends: a statement that would lock or change one of them waits.
async fn lock_every_row(pool: &PgPool) -> sqlx::Transaction<'static, sqlx::Postgres> {
    let mut transaction = pool.begin().await.expect("transaction");
    sqlx::query(
        "DO $$
         DECLARE name text;
         BEGIN
             FOR name IN SELECT tablename FROM pg_tables WHERE schemaname = 'public' LOOP
                 EXECUTE format('SELECT 1 FROM %I FOR SHARE', name);
             END LOOP;
         END $$",
    )
    .execute(&mut *transaction)
    .await
    .expect("locks");
    transaction
}

#[foxden_test_database::test]
async fn an_unchanged_rescan_locks_no_rows_and_a_changed_nfo_is_saved(pool: PgPool) {
    let fixture = Fixture::new(pool).await;
    fixture.scan(0).await;
    // `ON CONFLICT DO UPDATE ... WHERE` locks a row it leaves alone: an
    // unchanged rescan must not send such rows at all.
    let locks = lock_every_row(&fixture.pool).await;
    let rescan = tokio::time::timeout(Duration::from_secs(30), fixture.scan(100)).await;
    locks.rollback().await.expect("rollback");
    let rescan = rescan.expect("the unchanged rescan waited for no row lock");
    assert_eq!(rescan.rows_written, 0, "unchanged rescan: {rescan:?}");
    assert!(rescan.changes.is_empty(), "no change: {:?}", rescan.changes);

    let before = fixture.row_versions().await;
    fs::write(
        fixture.media().join("Heat (1995)/movie.nfo"),
        "<movie><title>Heat Again</title><mpaa>R</mpaa><uniqueid type=\"tmdb\">949</uniqueid></movie>",
    )
    .expect("nfo");
    let changed = fixture.scan(200).await;
    let after = fixture.row_versions().await;
    assert!(changed.rows_written > 0, "saved: {changed:?}");
    let updated: Vec<&str> = changed
        .changes
        .updated
        .iter()
        .map(|item| item.name.as_str())
        .collect();
    assert_eq!(updated, ["Heat Again"], "only the movie changed");
    let heat = fixture.stored_file("Heat (1995).mp4").await;
    assert_eq!(heat.names.name, "Heat Again", "the new title is stored");
    let rewritten: Vec<&String> = after.iter().filter(|row| !before.contains(row)).collect();
    let heat_row = format!("item {} ", heat.id.as_uuid());
    assert!(
        rewritten.len() == 1 && rewritten[0].starts_with(&heat_row),
        "only the movie's row is rewritten: {rewritten:?}"
    );
}

#[foxden_test_database::test]
async fn home_videos_are_stored_with_their_folders(pool: PgPool) {
    let fixture = Fixture::of_type(pool, LibraryType::HomeVideos).await;
    let first = fixture.scan(0).await;
    assert_eq!(first.probed, 1, "Ronin is no media");
    assert_eq!(
        fixture.kinds().await,
        [
            "AggregateFolder root",
            "CollectionFolder Movies",
            "Folder Heat (1995)",
            "Folder Ronin (1998)",
            "UserRootFolder Media Folders",
            "Video Heat (1995)",
            "Video Ronin (1998)",
        ],
        "folders and videos named after their files; the trailer is an extra"
    );
    let heat = fixture.stored_file("Heat (1995).mp4").await;
    assert_eq!(
        heat.names.name, "Heat (1995)",
        "its NFO is movie.nfo, not read"
    );
    let second = fixture.scan(100).await;
    assert_eq!(second.rows_written, 0, "unchanged rescan: {second:?}");
}

#[foxden_test_database::test]
async fn parental_ratings_are_scored_and_follow_the_nfo(pool: PgPool) {
    let fixture = Fixture::new(pool).await;
    fixture.scan(0).await;
    let ratings = || async {
        sqlx::query_as::<_, (String, Option<i32>, Option<i32>, Option<String>)>(
            "SELECT name, inherited_parental_rating_value, inherited_parental_rating_sub_value,
                    unrated_type
             FROM items WHERE kind IN ('Movie', 'Video') ORDER BY name",
        )
        .fetch_all(&fixture.pool)
        .await
        .expect("ratings")
    };
    let movie = Some("Movie".to_owned());
    assert_eq!(
        ratings().await,
        [
            ("Heat".to_owned(), Some(17), Some(0), movie.clone()),
            ("Ronin".to_owned(), None, None, movie.clone()),
            ("trailer".to_owned(), None, None, Some("Other".to_owned())),
        ]
    );
    fs::write(
        fixture.media().join("Heat (1995)/movie.nfo"),
        "<movie><title>Heat</title><mpaa>PG-13</mpaa></movie>",
    )
    .expect("nfo");
    fixture.scan(100).await;
    assert_eq!(
        ratings().await[0],
        ("Heat".to_owned(), Some(13), Some(0), movie),
        "rescored"
    );
}

#[foxden_test_database::test]
async fn vanished_files_are_removed_but_not_from_unreadable_folders(pool: PgPool) {
    let mut fixture = Fixture::new(pool).await;
    fixture.scan(0).await;
    fs::remove_dir_all(fixture.media().join("Heat (1995)")).expect("remove movie");
    let report = fixture.scan(100).await;
    assert_eq!(report.removed, 2, "the movie and its trailer");
    let mut removed: Vec<(ItemKind, bool)> = report
        .changes
        .removed
        .iter()
        .map(|item| (item.kind, item.parent_id.is_some()))
        .collect();
    removed.sort_by_key(|(kind, _)| kind.as_str());
    assert_eq!(
        removed,
        [(ItemKind::Movie, true), (ItemKind::Video, false)],
        "reported with their folders; an extra has an owner instead"
    );
    assert!(
        !fixture
            .kinds()
            .await
            .iter()
            .any(|name| name.contains("Heat") || name.contains("trailer")),
        "gone"
    );

    fixture
        .library
        .options
        .path_infos
        .push(MediaPathInfo::new("/does/not/exist"));
    fs::remove_dir_all(fixture.media().join("Ronin (1998)")).expect("remove movie");
    // Not empty: an empty media folder skips removals by itself.
    let other = fixture.media().join("Collateral (2004)");
    fs::create_dir_all(&other).expect("folder");
    fs::write(other.join("Collateral (2004).mkv"), "not media").expect("file");
    let report = fixture.scan(200).await;
    assert_eq!(
        report.unreadable_folders,
        [PathBuf::from("/does/not/exist")],
        "reported"
    );
    assert_eq!(report.removed, 0, "no removals while a folder is offline");
    assert!(
        fixture.kinds().await.contains(&"Movie Ronin".to_owned()),
        "kept"
    );
}

#[foxden_test_database::test]
async fn an_empty_media_folder_removes_nothing(pool: PgPool) {
    let fixture = Fixture::new(pool).await;
    fixture.scan(0).await;
    // A share not mounted leaves its mount point: an empty folder.
    for entry in fs::read_dir(fixture.media()).expect("list") {
        fs::remove_dir_all(entry.expect("entry").path()).expect("remove");
    }
    let report = fixture.scan(100).await;
    assert_eq!(report.unreadable_folders, [fixture.media()], "reported");
    assert_eq!(report.removed, 0, "no removals from an empty media folder");
    assert!(
        fixture.kinds().await.contains(&"Movie Ronin".to_owned()),
        "kept"
    );
}

#[foxden_test_database::test]
async fn a_folder_that_cannot_be_listed_removes_nothing(pool: PgPool) {
    use std::os::unix::fs::PermissionsExt;

    let fixture = Fixture::new(pool).await;
    fixture.scan(0).await;
    let locked = fixture.media().join("Ronin (1998)");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).expect("lock");
    if fs::read_dir(&locked).is_ok() {
        // Running as root: permissions do not stop the listing.
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).expect("unlock");
        return;
    }
    fs::remove_dir_all(fixture.media().join("Heat (1995)")).expect("remove movie");
    let report = fixture.scan(100).await;
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).expect("unlock");
    assert_eq!(report.unreadable_folders, [locked], "reported");
    assert_eq!(
        report.removed, 0,
        "no removals while a folder cannot be listed"
    );
    let kinds = fixture.kinds().await;
    assert!(
        kinds.iter().any(|name| name.contains("Ronin"))
            && kinds.iter().any(|name| name.contains("Heat")),
        "kept: {kinds:?}"
    );
}

#[foxden_test_database::test]
async fn a_folder_whose_entries_cannot_be_looked_up_removes_nothing(pool: PgPool) {
    use std::os::unix::fs::PermissionsExt;

    let fixture = Fixture::new(pool).await;
    fixture.scan(0).await;
    let locked = fixture.media().join("Ronin (1998)");
    // Readable but not searchable: listed, its entries not looked up.
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o444)).expect("lock");
    if fs::metadata(locked.join("Ronin (1998).mkv")).is_ok() {
        // Running as root: permissions do not stop the lookup.
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).expect("unlock");
        return;
    }
    fs::remove_dir_all(fixture.media().join("Heat (1995)")).expect("remove movie");
    let report = fixture.scan(100).await;
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).expect("unlock");
    assert_eq!(report.unreadable_folders, [locked], "reported");
    assert_eq!(
        report.removed, 0,
        "no removals while an entry cannot be looked up"
    );
    let kinds = fixture.kinds().await;
    assert!(
        kinds.iter().any(|name| name.contains("Ronin"))
            && kinds.iter().any(|name| name.contains("Heat")),
        "kept: {kinds:?}"
    );
}

/// A TV library of two series, Alpha and Bravo, of one episode each.
async fn two_series(pool: PgPool) -> Fixture {
    let fixture = Fixture::of_type(pool, LibraryType::TvShows).await;
    let media = fixture.media();
    // The fixture's movie folders would be series without seasons.
    for movie in ["Heat (1995)", "Ronin (1998)"] {
        fs::remove_dir_all(media.join(movie)).expect("remove");
    }
    for series in ["Alpha", "Bravo"] {
        let season = media.join(series).join("Season 01");
        fs::create_dir_all(&season).expect("folder");
        fs::write(season.join(format!("{series} - S01E01.mkv")), "not media").expect("episode");
    }
    fixture
}

/// The file names of the stored episodes, sorted.
async fn episodes(fixture: &Fixture) -> Vec<String> {
    let paths: Vec<String> = sqlx::query_scalar("SELECT path FROM items WHERE kind = 'Episode'")
        .fetch_all(&fixture.pool)
        .await
        .expect("episodes");
    let mut names = Vec::new();
    for path in paths {
        let name = Path::new(&path).file_name().expect("a file name");
        names.push(name.to_string_lossy().into_owned());
    }
    names.sort();
    names
}

#[foxden_test_database::test]
async fn a_folder_scan_covers_only_its_folders(pool: PgPool) {
    let fixture = two_series(pool).await;
    let media = fixture.media();
    fixture.scan(0).await;
    assert_eq!(
        episodes(&fixture).await,
        ["Alpha - S01E01.mkv", "Bravo - S01E01.mkv"]
    );
    // An import into Alpha, which the monitor names; Bravo changes too,
    // unseen.
    let alpha_season = media.join("Alpha/Season 01");
    fs::write(alpha_season.join("Alpha - S01E02.mkv"), "not media").expect("import");
    let bravo_season = media.join("Bravo/Season 01");
    fs::write(bravo_season.join("Bravo - S01E02.mkv"), "not media").expect("unseen");
    fs::remove_file(bravo_season.join("Bravo - S01E01.mkv")).expect("unseen");
    let report = fixture.scan_folders(100, &[media.join("Alpha")]).await;
    assert_eq!(report.removed, 0, "nothing outside Alpha is removed");
    let added: Vec<ItemKind> = report.changes.added.iter().map(|item| item.kind).collect();
    assert_eq!(added, [ItemKind::Episode], "the import");
    assert_eq!(report.files, 2, "only Alpha's files were walked");
    assert_eq!(
        episodes(&fixture).await,
        [
            "Alpha - S01E01.mkv",
            "Alpha - S01E02.mkv",
            "Bravo - S01E01.mkv"
        ]
    );
    let report = fixture.scan(200).await;
    assert_eq!(report.removed, 1, "a full scan sees Bravo's change");
    assert_eq!(
        episodes(&fixture).await,
        [
            "Alpha - S01E01.mkv",
            "Alpha - S01E02.mkv",
            "Bravo - S01E02.mkv"
        ]
    );
}

#[foxden_test_database::test]
async fn a_folder_scan_drops_a_removed_folder(pool: PgPool) {
    let fixture = two_series(pool).await;
    let media = fixture.media();
    fixture.scan(0).await;
    fs::remove_dir_all(media.join("Bravo")).expect("remove the series");
    let report = fixture.scan_folders(100, &[media.join("Bravo")]).await;
    assert!(
        report.unreadable_folders.is_empty(),
        "the media folder still holds Alpha: {:?}",
        report.unreadable_folders
    );
    let mut removed: Vec<ItemKind> = report
        .changes
        .removed
        .iter()
        .map(|item| item.kind)
        .collect();
    removed.sort_by_key(|kind| kind.as_str());
    assert_eq!(
        removed,
        [ItemKind::Episode, ItemKind::Season, ItemKind::Series],
        "the series and what it held"
    );
    assert_eq!(episodes(&fixture).await, ["Alpha - S01E01.mkv"]);
    // A media folder left empty may be a share not mounted.
    fs::remove_dir_all(media.join("Alpha")).expect("remove the series");
    let report = fixture.scan_folders(200, &[media.join("Alpha")]).await;
    assert_eq!(
        report.unreadable_folders,
        std::slice::from_ref(&media),
        "reported"
    );
    assert_eq!(report.removed, 0, "nothing removed from an empty folder");
    assert_eq!(episodes(&fixture).await, ["Alpha - S01E01.mkv"]);
}

/// The stored streams of `item`.
async fn stored_streams(fixture: &Fixture, item: ItemId) -> Vec<MediaStream> {
    let mut media = fixture
        .database
        .items()
        .media_of(&[item])
        .await
        .expect("reads");
    media.remove(&item).expect("an entry").streams
}

/// A subtitle in `testdata` to put beside a video.
fn sidecar_subtitle() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/subtitles/sidecars/movie.de.srt")
}

#[foxden_test_database::test]
async fn a_new_sidecar_of_an_unchanged_video_is_probed_alone(pool: PgPool) {
    let fixture = Fixture::new(pool).await;
    fixture.scan(0).await;
    let video = fixture.media().join("Heat (1995)/Heat (1995).mp4");
    let heat = fixture.stored_file("Heat (1995).mp4").await;
    let before = stored_streams(&fixture, heat.id).await;
    assert!(
        !before.is_empty() && before.iter().all(|stream| !stream.is_external),
        "the file's own streams: {before:?}"
    );
    // No video any more, its size and write time kept: a probe of it
    // would fail.
    let facts = fs::metadata(&video).expect("video");
    let zeros = vec![0_u8; usize::try_from(facts.len()).expect("size")];
    fs::write(&video, zeros).expect("overwrite");
    fs::File::options()
        .write(true)
        .open(&video)
        .expect("open")
        .set_modified(facts.modified().expect("write time"))
        .expect("set the time back");
    let subtitle = fixture.media().join("Heat (1995)/Heat (1995).de.srt");
    fs::copy(sidecar_subtitle(), &subtitle).expect("subtitle");
    fixture.scan(100).await;
    let after = stored_streams(&fixture, heat.id).await;
    assert_eq!(after.len(), before.len() + 1, "{after:?}");
    assert!(
        after[0].is_external && after[0].kind == MediaStreamType::Subtitle && after[0].index == 0,
        "the sidecar first: {:?}",
        after[0]
    );
    for (old, new) in before.iter().zip(&after[1..]) {
        assert_eq!(new.index, old.index + 1, "numbered after the sidecar");
        assert_eq!((new.kind, &new.codec), (old.kind, &old.codec), "kept");
    }
    let file = fixture.stored_file("Heat (1995).mp4").await.file;
    assert!(
        file.as_ref().is_some_and(|file| file.has_subtitles
            && file.sidecar_files == [subtitle.to_string_lossy().into_owned()]),
        "recorded: {file:?}"
    );
}

#[foxden_test_database::test]
async fn sidecar_streams_are_numbered_as_a_probe_of_the_whole_file_numbers_them(pool: PgPool) {
    let fixture = Fixture::new(pool).await;
    fixture.scan(0).await;
    let heat = fixture.stored_file("Heat (1995).mp4").await;
    let subtitle = fixture.media().join("Heat (1995)/Heat (1995).de.srt");
    fs::copy(sidecar_subtitle(), &subtitle).expect("subtitle");
    fixture.scan(100).await;
    let numbered = stored_streams(&fixture, heat.id).await;
    let whole = RefreshScope {
        root: heat.id,
        options: RefreshOptions {
            metadata: MetadataRefreshMode::FullRefresh,
            ..RefreshOptions::default()
        },
    };
    fixture.refresh(200, Some(&whole)).await;
    assert_eq!(
        numbered,
        stored_streams(&fixture, heat.id).await,
        "as a full probe"
    );
    // A second sidecar: numbers taken from the stored ones.
    fs::copy(
        sidecar_subtitle(),
        fixture.media().join("Heat (1995)/Heat (1995).fr.srt"),
    )
    .expect("subtitle");
    fixture.scan(300).await;
    let numbered = stored_streams(&fixture, heat.id).await;
    fixture.refresh(400, Some(&whole)).await;
    assert_eq!(
        numbered,
        stored_streams(&fixture, heat.id).await,
        "as a full probe"
    );
    // All gone: the whole file is probed again.
    for language in ["de", "fr"] {
        fs::remove_file(
            fixture
                .media()
                .join(format!("Heat (1995)/Heat (1995).{language}.srt")),
        )
        .expect("remove");
    }
    fixture.scan(500).await;
    let streams = stored_streams(&fixture, heat.id).await;
    assert!(
        streams.iter().all(|stream| !stream.is_external),
        "{streams:?}"
    );
}

/// The server's trickplay folder below the program data folder `data_dir`.
fn trickplay_store(data_dir: &Path) -> TrickplayStore {
    TrickplayStore::in_folder(&TrickplayStore::default_root(
        &ServerPaths::internal_data_dir_of(data_dir),
    ))
}

/// An item's trickplay folders, in both places a library may keep them.
struct TrickplayFolders {
    data_folder: PathBuf,
    with_media: PathBuf,
}

impl TrickplayFolders {
    /// Whether each is there: the data folder's, then the media's.
    fn exist(&self) -> [bool; 2] {
        [self.data_folder.exists(), self.with_media.exists()]
    }
}

/// A trickplay set of `item`, its sheets in both places; the folders.
async fn trickplay_set(fixture: &Fixture, item: &Item) -> TrickplayFolders {
    let info = TrickplayInfo {
        item_id: item.id,
        width: 320,
        height: 180,
        tile_width: 10,
        tile_height: 10,
        thumbnail_count: 3,
        interval: 10_000,
        bandwidth: 1000,
    };
    fixture
        .database
        .trickplay()
        .save(&info)
        .await
        .expect("saved");
    let media = Path::new(item.path.as_deref().expect("a file"));
    let store = trickplay_store(&fixture.data_dir);
    let folders = TrickplayFolders {
        data_folder: store.item_dir(item.id),
        with_media: trickplay_placement::beside_media(media),
    };
    for folder in [&folders.data_folder, &folders.with_media] {
        let set = folder.join(info.folder_name());
        fs::create_dir_all(&set).expect("set folder");
        fs::write(set.join("0.jpg"), "sheet").expect("sheet");
    }
    folders
}

/// `SaveTrickplayWithMedia` is stored but never acted on (ADR 0070): a
/// set beside the media is not the server's, even then, lock or no lock
/// (tests never run locked).
#[foxden_test_database::test]
async fn trickplay_beside_the_media_stays_even_saved_there(pool: PgPool) {
    let mut fixture = Fixture::new(pool).await;
    fixture.data_dir = fixture.dir.path().join("program-data");
    fixture.library.options.save_trickplay_with_media = true;
    fixture
        .database
        .libraries()
        .update_options(fixture.library.id, &fixture.library.options)
        .await
        .expect("trickplay setting");
    fixture.scan(0).await;
    let heat = fixture.stored_file("Heat (1995).mp4").await;
    let folders = trickplay_set(&fixture, &heat).await;
    let later = SystemTime::now() + Duration::from_secs(60);
    fs::File::options()
        .write(true)
        .open(heat.path.as_deref().expect("a file"))
        .expect("opens")
        .set_modified(later)
        .expect("touches");
    fixture.scan(120).await;
    assert!(
        folders.exist() == [false, true],
        "the server's set goes, the one beside the media stays: {:?}",
        folders.exist()
    );
}

#[foxden_test_database::test]
async fn trickplay_goes_with_a_changed_or_removed_file(pool: PgPool) {
    let mut fixture = Fixture::new(pool).await;
    fixture.data_dir = fixture.dir.path().join("program-data");
    fixture.scan(0).await;
    let heat = fixture.stored_file("Heat (1995).mp4").await;
    let trailer = fixture.stored_file("trailer.mp4").await;
    let heat_folders = trickplay_set(&fixture, &heat).await;
    let trailer_folders = trickplay_set(&fixture, &trailer).await;
    fixture.scan(6).await;
    assert_eq!(
        fixture.trickplay_sets(heat.id).await,
        1,
        "an unchanged file keeps its set"
    );
    assert!(heat_folders.exist() == [true, true], "and its sheets");

    let later = SystemTime::now() + Duration::from_secs(60);
    fs::File::options()
        .write(true)
        .open(heat.path.as_deref().expect("a file"))
        .expect("opens")
        .set_modified(later)
        .expect("touches");
    fixture.scan(120).await;
    assert_eq!(
        fixture.trickplay_sets(heat.id).await,
        0,
        "a changed file loses its set"
    );
    assert!(
        heat_folders.exist() == [false, true],
        "in the data folder; the one beside the media is not the server's (ADR 0070)"
    );
    assert_eq!(
        fixture.trickplay_sets(trailer.id).await,
        1,
        "the others are kept"
    );

    fs::remove_dir_all(fixture.media().join("Heat (1995)")).expect("remove movie");
    fixture.scan(200).await;
    assert_eq!(
        fixture.trickplay_sets(trailer.id).await,
        0,
        "a removed item's rows go"
    );
    assert!(
        !trailer_folders.data_folder.exists(),
        "and its folder in the data folder"
    );
}

#[foxden_test_database::test]
async fn removed_libraries_lose_their_items(pool: PgPool) {
    let fixture = Fixture::new(pool).await;
    fixture.scan(0).await;
    assert_eq!(
        foxden_library::scan::remove_deleted_libraries(&fixture.database)
            .await
            .unwrap(),
        0,
        "still there"
    );
    fixture
        .database
        .libraries()
        .delete(fixture.library.id)
        .await
        .unwrap();
    assert_eq!(
        foxden_library::scan::remove_deleted_libraries(&fixture.database)
            .await
            .unwrap(),
        1,
        "folder removed"
    );
    assert_eq!(
        fixture.kinds().await,
        ["AggregateFolder root", "UserRootFolder Media Folders"],
        "everything below went with it"
    );
    let _ = ItemKind::Movie;
}

#[foxden_test_database::test]
async fn the_coordinator_scans_on_request(pool: PgPool) {
    use std::sync::Arc;

    use foxden_library::scan::RefreshState;
    use foxden_library::scan::ScanConfig;
    use foxden_library::scan::ScanCoordinator;

    let fixture = Fixture::new(pool).await;
    let config = || ScanConfig {
        data_dir: PathBuf::from(DATA_DIR),
        cache_dir: PathBuf::from("/nonexistent/cache"),
        trickplay: trickplay_store(Path::new(DATA_DIR)),
        item_path_case: PathCase::Sensitive,
        person_path_case: PathCase::Insensitive,
        sort: SortSettings::default(),
        parallelism: 2,
        metadata_country_code: "US".to_owned(),
        metadata_language: "en".to_owned(),
        chapters: ChapterSettings::default(),
        probe_hook: None,
        fallback_probe: None,
        change_hook: None,
        progress_hook: None,
        local_providers: local_providers(),
        content_types: Vec::new(),
        disabled_image_fetchers: Vec::new(),
        disc_folders: true,
    };
    let coordinator = Arc::new(ScanCoordinator::new(
        fixture.database.clone(),
        Arc::new(config),
    ));
    let shutdown = tokio_util::sync::CancellationToken::new();
    let runner = {
        let coordinator = Arc::clone(&coordinator);
        let shutdown = shutdown.clone();
        tokio::spawn(async move {
            coordinator
                .run(Some(std::time::Duration::from_secs(3600)), shutdown)
                .await;
        })
    };
    assert_eq!(
        coordinator.refresh_state(fixture.library.id),
        RefreshState::Idle,
        "idle first"
    );
    let full_scans = coordinator.subscribe_full_scans();
    coordinator.scan_and_wait().await;
    assert_eq!(*full_scans.borrow(), 1, "a finished full scan is counted");
    assert!(
        fixture.kinds().await.contains(&"Movie Heat".to_owned()),
        "scanned: {:?}",
        fixture.kinds().await
    );
    assert_eq!(
        coordinator.refresh_state(fixture.library.id),
        RefreshState::Idle,
        "idle after"
    );
    let heat_id = ItemId::from_key(
        ItemKind::Movie,
        &fixture
            .media()
            .join("Heat (1995)/Heat (1995).mp4")
            .to_string_lossy(),
        DATA_DIR,
        PathCase::Sensitive,
    )
    .expect("id");
    let items = fixture.database.items();
    let mut heat = items.get(heat_id).await.expect("reads").expect("stored");
    heat.names.name = "Edited".to_owned();
    items.save(&heat).await.expect("saves");
    coordinator.scan_and_wait().await;
    let name = async || {
        items
            .get(heat_id)
            .await
            .expect("reads")
            .expect("stored")
            .names
            .name
    };
    assert_eq!(name().await, "Edited", "a scan keeps the edit");
    coordinator
        .refresh_and_wait(RefreshScope {
            root: fixture.library.id,
            options: RefreshOptions {
                metadata: MetadataRefreshMode::FullRefresh,
                ..RefreshOptions::default()
            },
        })
        .await;
    assert_eq!(
        name().await,
        "Heat",
        "a library refresh reads the NFO again"
    );
    let other_media = fixture.dir.path().join("other");
    fs::create_dir_all(other_media.join("Ronin (1998)")).expect("folder");
    fs::write(other_media.join("Ronin (1998)/Ronin (1998).mkv"), "x").expect("file");
    let mut options = LibraryOptions::default();
    options
        .path_infos
        .push(MediaPathInfo::new(&other_media.to_string_lossy()));
    let other = Library {
        id: ItemId::from_uuid(uuid::Uuid::from_u128(8)),
        name: "Other".to_owned(),
        library_type: Some(LibraryType::Movies),
        options,
    };
    fixture
        .database
        .libraries()
        .insert(&other)
        .await
        .expect("library row");
    let movies_in = async |library: ItemId| {
        let mut names = Vec::new();
        let query = foxden_db::ItemQuery {
            include_kinds: vec![ItemKind::Movie],
            ..foxden_db::ItemQuery::default()
        };
        let found = fixture.database.items().query(&query).await.expect("items");
        for item in found.items {
            if item.kind == ItemKind::Movie && item.links.top_parent_id == Some(library) {
                names.push(item.names.name);
            }
        }
        names.sort();
        names
    };
    let heat_refresh = RefreshScope {
        root: heat_id,
        options: RefreshOptions::default(),
    };
    coordinator.refresh_and_wait(heat_refresh).await;
    assert!(
        movies_in(other.id).await.is_empty(),
        "a refresh of an item scans only its library"
    );
    coordinator.scan_and_wait().await;
    assert_eq!(
        movies_in(other.id).await,
        ["Ronin"],
        "a full scan covers both"
    );
    fs::create_dir_all(other_media.join("Alien (1979)")).expect("folder");
    fs::write(other_media.join("Alien (1979)/Alien (1979).mkv"), "x").expect("file");
    let other_refresh = RefreshScope {
        root: other.id,
        options: RefreshOptions::default(),
    };
    coordinator.refresh_and_wait(other_refresh).await;
    assert_eq!(
        movies_in(other.id).await,
        ["Alien", "Ronin"],
        "its library's scan"
    );
    fs::remove_dir_all(other_media.join("Ronin (1998)")).expect("remove");
    fs::create_dir_all(other_media.join("Blade (1998)")).expect("folder");
    fs::write(other_media.join("Blade (1998)/Blade (1998).mkv"), "x").expect("file");
    coordinator
        .scan_folders_and_wait(other.id, vec![other_media.join("Blade (1998)")])
        .await;
    assert_eq!(
        movies_in(other.id).await,
        ["Alien", "Blade", "Ronin"],
        "a folder scan covers its folder only"
    );
    shutdown.cancel();
    runner.await.expect("the loop ends on shutdown");
}

/// A running scan loop and library monitor, stopped by `shutdown`.
struct Background {
    scans: std::sync::Arc<foxden_library::scan::ScanCoordinator>,
    shutdown: tokio_util::sync::CancellationToken,
    tasks: tokio::task::JoinSet<()>,
}

impl Background {
    fn start(database: &Database) -> Self {
        use std::sync::Arc;
        use std::time::Duration;

        use foxden_library::scan::MonitorSettings;
        use foxden_library::scan::ScanConfig;
        use foxden_library::scan::ScanCoordinator;

        let config = || ScanConfig {
            data_dir: PathBuf::from(DATA_DIR),
            cache_dir: PathBuf::from("/nonexistent/cache"),
            trickplay: trickplay_store(Path::new(DATA_DIR)),
            item_path_case: PathCase::Sensitive,
            person_path_case: PathCase::Insensitive,
            sort: SortSettings::default(),
            parallelism: 2,
            metadata_country_code: "US".to_owned(),
            metadata_language: "en".to_owned(),
            chapters: ChapterSettings::default(),
            probe_hook: None,
            fallback_probe: None,
            change_hook: None,
            progress_hook: None,
            local_providers: local_providers(),
            content_types: Vec::new(),
            disabled_image_fetchers: Vec::new(),
            disc_folders: true,
        };
        let scans = Arc::new(ScanCoordinator::new(database.clone(), Arc::new(config)));
        let shutdown = tokio_util::sync::CancellationToken::new();
        let mut tasks = tokio::task::JoinSet::new();
        let runner = Arc::clone(&scans);
        let token = shutdown.clone();
        tasks.spawn(async move { runner.run(Some(Duration::from_secs(3600)), token).await });
        let settings = MonitorSettings {
            delay: Arc::new(|| Duration::from_millis(200)),
            refresh: Duration::from_millis(50),
        };
        tasks.spawn(foxden_library::scan::run_library_monitor(
            database.clone(),
            Arc::clone(&scans),
            settings,
            shutdown.clone(),
        ));
        Self {
            scans,
            shutdown,
            tasks,
        }
    }

    async fn stop(mut self) {
        self.shutdown.cancel();
        while let Some(joined) = self.tasks.join_next().await {
            joined.expect("tasks end on shutdown");
        }
    }
}

/// Adds a movie while the monitor runs; whether it got scanned.
async fn monitored_change_scanned(pool: PgPool, monitored: bool) -> bool {
    use std::time::Duration;

    let mut fixture = Fixture::new(pool).await;
    fixture.library.options.enable_realtime_monitor = monitored;
    fixture
        .database
        .libraries()
        .update_options(fixture.library.id, &fixture.library.options)
        .await
        .expect("monitor setting");
    let background = Background::start(&fixture.database);
    background.scans.scan_and_wait().await;
    // Let the monitor pick up the folder, then add a movie.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let path = fixture
        .media()
        .join("Collateral (2004)/Collateral (2004).mkv");
    fs::create_dir_all(path.parent().expect("parent")).expect("folder");
    fs::write(&path, "x").expect("file");
    let mut found = false;
    let attempts = if monitored { 100 } else { 10 };
    for _ in 0..attempts {
        if fixture
            .kinds()
            .await
            .contains(&"Movie Collateral".to_owned())
        {
            found = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    background.stop().await;
    found
}

#[foxden_test_database::test]
async fn the_monitor_rescans_after_changes(pool: PgPool) {
    assert!(
        monitored_change_scanned(pool, true).await,
        "the change was scanned"
    );
}

#[foxden_test_database::test]
async fn unmonitored_libraries_wait_for_a_scan(pool: PgPool) {
    assert!(
        !monitored_change_scanned(pool, false).await,
        "no scan without the monitor"
    );
}

#[foxden_test_database::test]
async fn local_artwork_is_stored_and_kept(pool: PgPool) {
    let f = Fixture::new(pool).await;
    let heat = f.media().join("Heat (1995)");
    for name in [
        "poster.jpg",
        "clearlogo.png",
        "fanart.jpg",
        "extrafanart/fanart2.jpg",
    ] {
        let path = heat.join(name);
        fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        fs::write(&path, "image").expect("image");
    }
    f.scan(5).await;
    let heat_id = ItemId::from_key(
        ItemKind::Movie,
        &heat.join("Heat (1995).mp4").to_string_lossy(),
        DATA_DIR,
        PathCase::Sensitive,
    )
    .expect("id");
    let stored = f
        .database
        .items()
        .get(heat_id)
        .await
        .expect("reads")
        .expect("stored");
    let kinds: Vec<(ImageType, String)> = stored
        .images
        .iter()
        .map(|image| {
            let name = Path::new(&image.path)
                .file_name()
                .expect("name")
                .to_string_lossy();
            (image.kind, name.into_owned())
        })
        .collect();
    assert_eq!(
        kinds,
        [
            (ImageType::Backdrop, "fanart.jpg".to_owned()),
            (ImageType::Backdrop, "fanart2.jpg".to_owned()),
            (ImageType::Logo, "clearlogo.png".to_owned()),
            (ImageType::Primary, "poster.jpg".to_owned()),
        ],
        "found, in order within each kind (loaded by kind name)"
    );
    assert!(
        stored
            .images
            .iter()
            .all(|image| image.date_modified.is_some())
    );
    sqlx::query("UPDATE item_images SET width = 1000, height = 1500, blurhash = 'x'")
        .execute(&f.pool)
        .await
        .expect("reads images");
    let before = f.row_versions().await;
    let report = f.scan(6).await;
    assert_eq!(report.rows_written, 0, "unchanged artwork writes nothing");
    assert_eq!(f.row_versions().await, before);
    let poster = |item: &foxden_core::Item| {
        item.images
            .iter()
            .find(|image| image.kind == ImageType::Primary)
            .cloned()
            .expect("a poster")
    };
    let kept = f
        .database
        .items()
        .get(heat_id)
        .await
        .expect("reads")
        .expect("stored");
    assert_eq!(
        (poster(&kept).width, poster(&kept).blurhash.as_deref()),
        (1000, Some("x"))
    );
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
    fs::File::options()
        .write(true)
        .open(heat.join("poster.jpg"))
        .expect("opens")
        .set_modified(later)
        .expect("touches");
    fs::remove_file(heat.join("clearlogo.png")).expect("removes");
    f.scan(120).await;
    let changed = f
        .database
        .items()
        .get(heat_id)
        .await
        .expect("reads")
        .expect("stored");
    assert_eq!(poster(&changed).width, 0, "a changed file is read again");
    assert!(
        changed
            .images
            .iter()
            .all(|image| image.kind != ImageType::Logo),
        "removed"
    );
    let backdrop = changed
        .images
        .iter()
        .find(|image| image.kind == ImageType::Backdrop);
    assert_eq!(
        backdrop.map(|image| image.width),
        Some(1000),
        "unchanged ones keep theirs"
    );
}

#[foxden_test_database::test]
async fn embedded_cover_art_is_extracted_and_kept(pool: PgPool) {
    let mut f = Fixture::new(pool).await;
    let music = f.dir.path().join("music");
    let album = music.join("Flac Artist/Flac Album");
    fs::create_dir_all(&album).expect("folder");
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/media/cover.flac");
    let track_path = album.join("02 - Flac Title.flac");
    fs::copy(&source, &track_path).expect("copy");
    let mut options = LibraryOptions::default();
    options
        .path_infos
        .push(MediaPathInfo::new(&music.to_string_lossy()));
    f.library = Library {
        id: ItemId::from_uuid(uuid::Uuid::from_u128(8)),
        name: "Music".to_owned(),
        library_type: Some(LibraryType::Music),
        options,
    };
    f.database
        .libraries()
        .insert(&f.library)
        .await
        .expect("library row");
    f.scan(5).await;
    let track_id = ItemId::from_key(
        ItemKind::Audio,
        &track_path.to_string_lossy(),
        DATA_DIR,
        PathCase::Sensitive,
    )
    .expect("id");
    let images = async || {
        f.database
            .items()
            .get(track_id)
            .await
            .expect("reads")
            .expect("stored")
            .images
    };
    let extracted = images().await;
    assert_eq!(extracted.len(), 1, "{extracted:?}");
    let album_id = ItemId::from_key(
        ItemKind::MusicAlbum,
        &album.to_string_lossy(),
        DATA_DIR,
        PathCase::Sensitive,
    )
    .expect("id");
    let items = f.database.items();
    let album_item = items.get(album_id).await.expect("reads").expect("album");
    let track = items.get(track_id).await.expect("reads").expect("track");
    assert!(track.run_time_ticks.is_some(), "probed");
    assert_eq!(
        album_item.run_time_ticks, track.run_time_ticks,
        "an album lasts as long as its tracks (P15.8e)"
    );
    assert_eq!(
        album_item.values.artists, track.values.artists,
        "from the tracks"
    );
    let cover = &extracted[0];
    assert_eq!(cover.kind, ImageType::Primary);
    assert!(
        cover.path.starts_with(
            &f.dir
                .path()
                .join("cache/extracted-audio-images")
                .to_string_lossy()
                .into_owned()
        ),
        "{}",
        cover.path
    );
    let embedded = foxden_probe::probe_file(&source).expect("probes").pictures;
    assert_eq!(
        fs::read(&cover.path).expect("written"),
        embedded[0].data,
        "the picture's bytes"
    );
    let report = f.scan(6).await;
    assert_eq!(report.rows_written, 0, "an unchanged track keeps its cover");
    assert_eq!(images().await, extracted);
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
    fs::File::options()
        .write(true)
        .open(&track_path)
        .expect("opens")
        .set_modified(later)
        .expect("touch");
    f.scan(70).await;
    assert_eq!(images().await, extracted, "reprobed: the same cached file");
}

#[foxden_test_database::test]
async fn nfo_artwork_fills_kinds_without_folder_artwork(pool: PgPool) {
    let f = Fixture::new(pool).await;
    let heat = f.media().join("Heat (1995)");
    fs::write(heat.join("fanart.jpg"), "image").expect("fanart");
    let banner = f.dir.path().join("elsewhere/banner.jpg");
    fs::create_dir_all(banner.parent().expect("parent")).expect("folder");
    fs::write(&banner, "image").expect("banner");
    let nfo = heat.join("movie.nfo");
    fs::write(
        &nfo,
        format!(
            "<movie><title>Heat</title>\
             <thumb aspect=\"poster\">https://images.example/heat.jpg</thumb>\
             <thumb aspect=\"banner\">file://{}</thumb>\
             <thumb aspect=\"clearlogo\">/nowhere/logo.png</thumb>\
             <thumb aspect=\"clearart\">{}</thumb>\
             <fanart><thumb>https://images.example/fanart.jpg</thumb></fanart>\
             <actor><name>Al Pacino</name><thumb>https://images.example/pacino.jpg</thumb></actor></movie>",
            banner.display(),
            f.dir.path().join("elsewhere").display()
        ),
    )
    .expect("nfo");
    let heat_id = ItemId::from_key(
        ItemKind::Movie,
        &heat.join("Heat (1995).mp4").to_string_lossy(),
        DATA_DIR,
        PathCase::Sensitive,
    )
    .expect("id");
    let images = async || {
        let item = f
            .database
            .items()
            .get(heat_id)
            .await
            .expect("reads")
            .expect("stored");
        let mut found: Vec<(ImageType, ImageSource, String)> = item
            .images
            .into_iter()
            .map(|image| (image.kind, image.source, image.path))
            .collect();
        found.sort();
        found
    };
    f.scan(5).await;
    let first = images().await;
    assert_eq!(
        first,
        [
            (
                ImageType::Primary,
                ImageSource::Nfo,
                "https://images.example/heat.jpg".to_owned()
            ),
            (
                ImageType::Backdrop,
                ImageSource::Folder,
                heat.join("fanart.jpg").to_string_lossy().into_owned()
            ),
            (
                ImageType::Banner,
                ImageSource::Nfo,
                banner.to_string_lossy().into_owned()
            ),
        ],
        "folder fanart wins, a missing file or a folder is skipped"
    );
    let stored = f
        .database
        .items()
        .get(heat_id)
        .await
        .expect("reads")
        .expect("stored");
    let remote = stored
        .images
        .iter()
        .find(|image| image.path.starts_with("https:"))
        .expect("the URL");
    assert_eq!(remote.blurhash, None, "a URL is not read on scans");
    assert_eq!(
        stored.people[0].image_url.as_deref(),
        Some("https://images.example/pacino.jpg"),
        "an actor's photo URL"
    );
    let report = f.scan(6).await;
    assert_eq!(report.rows_written, 0, "kept while the NFO is unchanged");
    assert_eq!(images().await, first);
    fs::write(heat.join("poster.jpg"), "image").expect("poster");
    f.scan(7).await;
    let primary: Vec<_> = images()
        .await
        .into_iter()
        .filter(|(kind, _, _)| *kind == ImageType::Primary)
        .collect();
    assert_eq!(
        primary,
        [(
            ImageType::Primary,
            ImageSource::Folder,
            heat.join("poster.jpg").to_string_lossy().into_owned()
        )],
        "new folder artwork replaces the NFO's"
    );
    fs::write(&nfo, "<movie><title>Heat</title></movie>").expect("nfo");
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
    fs::File::options()
        .write(true)
        .open(&nfo)
        .expect("opens")
        .set_modified(later)
        .expect("touch");
    f.scan(70).await;
    assert!(
        images()
            .await
            .iter()
            .all(|(_, source, _)| *source == ImageSource::Folder),
        "a reread NFO without images drops its images"
    );
}

#[foxden_test_database::test]
async fn video_pictures_fill_missing_kinds(pool: PgPool) {
    let f = Fixture::new(pool).await;
    let ronin = f.media().join("Ronin (1998)/Ronin (1998).mkv");
    let source =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/media/image_attachments.mka");
    fs::copy(&source, &ronin).expect("copy");
    f.scan(5).await;
    let ronin_id = ItemId::from_key(
        ItemKind::Movie,
        &ronin.to_string_lossy(),
        DATA_DIR,
        PathCase::Sensitive,
    )
    .expect("id");
    let images = async || {
        f.database
            .items()
            .get(ronin_id)
            .await
            .expect("reads")
            .expect("stored")
            .images
    };
    let extracted = images().await;
    assert_eq!(extracted.len(), 1, "{extracted:?}");
    let poster = &extracted[0];
    assert_eq!(
        (poster.kind, poster.source),
        (ImageType::Primary, ImageSource::Embedded)
    );
    assert!(poster.path.ends_with("/primary.jpg"), "{}", poster.path);
    let embedded = foxden_probe::probe_file(&source).expect("probes").pictures;
    assert_eq!(
        fs::read(&poster.path).expect("written"),
        embedded[0].data,
        "cover.jpg"
    );
    assert_eq!(f.scan(6).await.rows_written, 0, "kept while unchanged");
    fs::write(f.media().join("Ronin (1998)/poster.jpg"), "image").expect("poster");
    f.scan(7).await;
    let after: Vec<ImageSource> = images().await.iter().map(|image| image.source).collect();
    assert_eq!(after, [ImageSource::Folder], "folder artwork wins");
    fs::remove_file(f.media().join("Ronin (1998)/poster.jpg")).expect("removes");
    f.scan(8).await;
    assert!(
        images().await.is_empty(),
        "an unchanged file is not probed again"
    );
    let scope = |images| RefreshScope {
        root: ronin_id,
        options: RefreshOptions {
            metadata: MetadataRefreshMode::Default,
            images,
            ..RefreshOptions::default()
        },
    };
    f.refresh(9, Some(&scope(MetadataRefreshMode::Default)))
        .await;
    assert!(
        images().await.is_empty(),
        "a default image refresh keeps the probe"
    );
    f.refresh(10, Some(&scope(MetadataRefreshMode::FullRefresh)))
        .await;
    let refreshed: Vec<(ImageType, ImageSource)> = images()
        .await
        .iter()
        .map(|image| (image.kind, image.source))
        .collect();
    assert_eq!(
        refreshed,
        [(ImageType::Primary, ImageSource::Embedded)],
        "a full image refresh extracts the picture again"
    );
}

#[foxden_test_database::test]
async fn a_media_refresh_reads_new_pictures_and_keeps_deleted_ones_out(pool: PgPool) {
    let f = Fixture::new(pool).await;
    let ronin = f.media().join("Ronin (1998)/Ronin (1998).mkv");
    let source =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/media/image_attachments.mka");
    fs::copy(&source, &ronin).expect("copy");
    f.scan(5).await;
    let ronin_id = ItemId::from_key(
        ItemKind::Movie,
        &ronin.to_string_lossy(),
        DATA_DIR,
        PathCase::Sensitive,
    )
    .expect("id");
    let sort = SortSettings::default();
    let trickplay = trickplay_store(&f.data_dir);
    let permits = IoPermits::new(4);
    let chapters = ChapterSettings::default();
    let providers = local_providers();
    let cache_dir = f.dir.path().join("cache");
    let settings = ScanSettings {
        data_dir: &f.data_dir,
        cache_dir: &cache_dir,
        trickplay: &trickplay,
        item_path_case: PathCase::Sensitive,
        person_path_case: PathCase::Insensitive,
        sort: &sort,
        permits: &permits,
        now: Utc::now(),
        metadata_country_code: "US",
        metadata_language: "en",
        chapters: &chapters,
        probe_hook: None,
        fallback_probe: None,
        local_providers: &providers,
        content_types: &[],
        disabled_image_fetchers: &[],
        disc_folders: true,
        refresh: &[],
        folders: None,
    };
    let stored = async || {
        f.database
            .items()
            .get(ronin_id)
            .await
            .expect("reads")
            .expect("stored")
    };
    let refreshed = foxden_library::scan::refresh_item_media(&f.database, ronin_id, &settings)
        .await
        .expect("refreshes");
    assert!(refreshed, "a stored file");
    let mut item = stored().await;
    assert!(
        item.images.len() == 1 && item.images[0].blurhash.is_some(),
        "the extracted picture is read, as a scan reads it: {:?}",
        item.images
    );
    let image = item.images.remove(0);
    item.hidden_images.push(foxden_core::HiddenImage {
        kind: image.kind,
        path: image.path,
    });
    f.database.items().save_images(&item).await.expect("saves");
    foxden_library::scan::refresh_item_media(&f.database, ronin_id, &settings)
        .await
        .expect("refreshes");
    let after = stored().await;
    assert!(
        after.images.is_empty(),
        "a deleted picture stays out: {:?}",
        after.images
    );
    assert_eq!(after.hidden_images.len(), 1, "and stays hidden");
}

/// Where the stored images of `id` come from.
async fn image_sources(database: &Database, id: ItemId) -> Vec<ImageSource> {
    let item = database.items().get(id).await.expect("reads");
    let images = item.expect("stored").images;
    images.iter().map(|image| image.source).collect()
}

#[foxden_test_database::test]
async fn video_pictures_follow_the_librarys_image_fetchers(pool: PgPool) {
    let mut f = Fixture::new(pool).await;
    // As jellyfin-web creates a movie library: the embedded extractor off.
    f.library.options.type_options.push(TypeOptions {
        item_type: "Movie".to_owned(),
        image_fetchers: vec!["Screen Grabber".to_owned()],
        ..TypeOptions::default()
    });
    let ronin = f.media().join("Ronin (1998)/Ronin (1998).mkv");
    let source =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/media/image_attachments.mka");
    fs::copy(&source, &ronin).expect("copy");
    f.scan(5).await;
    let ronin_id = ItemId::from_key(
        ItemKind::Movie,
        &ronin.to_string_lossy(),
        DATA_DIR,
        PathCase::Sensitive,
    )
    .expect("id");
    let sources = || image_sources(&f.database, ronin_id);
    assert!(sources().await.is_empty(), "the extractor is off");
    let touch = |seconds: u64| {
        let later = SystemTime::now() + Duration::from_secs(seconds);
        fs::File::options()
            .write(true)
            .open(&ronin)
            .expect("opens")
            .set_modified(later)
            .expect("touch");
    };
    f.library.options.type_options[0]
        .image_fetchers
        .push("embedded image extractor".to_owned());
    touch(60);
    f.scan(70).await;
    assert_eq!(
        sources().await,
        [ImageSource::Embedded],
        "turned on (case ignored): extracted when the file is probed"
    );
    f.library.options.type_options[0].image_fetchers.clear();
    touch(120);
    f.scan(130).await;
    assert_eq!(
        sources().await,
        [ImageSource::Embedded],
        "turned off again: a reprobed file keeps the picture it had"
    );
}

#[foxden_test_database::test]
async fn locked_items_take_embedded_pictures_only_on_a_full_image_refresh(pool: PgPool) {
    let f = Fixture::new(pool).await;
    let folder = f.media().join("Ronin (1998)");
    fs::create_dir_all(&folder).expect("folder");
    let ronin = folder.join("Ronin (1998).mkv");
    let source =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/media/image_attachments.mka");
    fs::copy(&source, &ronin).expect("copy");
    fs::write(
        folder.join("Ronin (1998).nfo"),
        "<movie><title>Ronin</title><lockdata>true</lockdata></movie>",
    )
    .expect("nfo");
    f.scan(5).await;
    let ronin_id = ItemId::from_key(
        ItemKind::Movie,
        &ronin.to_string_lossy(),
        DATA_DIR,
        PathCase::Sensitive,
    )
    .expect("id");
    assert!(
        image_sources(&f.database, ronin_id).await.is_empty(),
        "a locked item's scan runs no image fetcher"
    );
    let scope = |images| RefreshScope {
        root: ronin_id,
        options: RefreshOptions {
            metadata: MetadataRefreshMode::Default,
            images,
            ..RefreshOptions::default()
        },
    };
    f.refresh(10, Some(&scope(MetadataRefreshMode::Default)))
        .await;
    assert!(
        image_sources(&f.database, ronin_id).await.is_empty(),
        "nor a default image refresh"
    );
    f.refresh(20, Some(&scope(MetadataRefreshMode::FullRefresh)))
        .await;
    assert!(
        image_sources(&f.database, ronin_id)
            .await
            .contains(&ImageSource::Embedded),
        "a full image refresh does (ProviderManager.CanRefreshImages)"
    );
}

#[foxden_test_database::test]
async fn replace_all_images_reads_nfo_images_again_and_keeps_uploads(pool: PgPool) {
    let f = Fixture::new(pool).await;
    let heat = f.media().join("Heat (1995)");
    fs::create_dir_all(&heat).expect("folder");
    fs::write(heat.join("Heat (1995).mkv"), "x").expect("movie");
    fs::write(
        heat.join("Heat (1995).nfo"),
        "<movie><title>Heat</title><thumb aspect=\"poster\">https://example.com/p.jpg</thumb></movie>",
    )
    .expect("nfo");
    f.scan(5).await;
    let heat_id = ItemId::from_key(
        ItemKind::Movie,
        &heat.join("Heat (1995).mkv").to_string_lossy(),
        DATA_DIR,
        PathCase::Sensitive,
    )
    .expect("id");
    let items = f.database.items();
    let mut stored = items.get(heat_id).await.expect("reads").expect("stored");
    assert_eq!(stored.images.len(), 1, "{:?}", stored.images);
    assert_eq!(stored.images[0].source, ImageSource::Nfo);
    let mut upload = stored.images[0].clone();
    upload.kind = ImageType::Backdrop;
    upload.source = ImageSource::Uploaded;
    upload.path = "/var/lib/jellyfin/metadata/backdrop.jpg".to_owned();
    stored.images.push(upload);
    items.save(&stored).await.expect("saves");
    let scope = RefreshScope {
        root: heat_id,
        options: RefreshOptions {
            images: MetadataRefreshMode::FullRefresh,
            replace_all_images: true,
            ..RefreshOptions::default()
        },
    };
    let sources = async || {
        let mut sources: Vec<(ImageType, ImageSource)> = items
            .get(heat_id)
            .await
            .expect("reads")
            .expect("stored")
            .images
            .iter()
            .map(|image| (image.kind, image.source))
            .collect();
        sources.sort_by_key(|(kind, _)| kind.to_string());
        sources
    };
    f.refresh(6, Some(&scope)).await;
    assert_eq!(
        sources().await,
        [
            (ImageType::Backdrop, ImageSource::Uploaded),
            (ImageType::Primary, ImageSource::Nfo),
        ],
        "the unchanged NFO is read again; the upload stays"
    );
    fs::write(
        heat.join("Heat (1995).nfo"),
        "<movie><title>Heat</title></movie>",
    )
    .expect("nfo");
    f.refresh(7, Some(&scope)).await;
    assert_eq!(
        sources().await,
        [(ImageType::Backdrop, ImageSource::Uploaded)],
        "an image the NFO no longer names goes"
    );
}

#[foxden_test_database::test]
async fn image_sizes_and_blurhashes_are_read_once(pool: PgPool) {
    let f = Fixture::new(pool).await;
    let heat = f.media().join("Heat (1995)");
    image::RgbImage::from_fn(300, 450, |x, y| {
        image::Rgb([
            u8::try_from(x % 256).expect("byte"),
            u8::try_from(y % 256).expect("byte"),
            90,
        ])
    })
    .save(heat.join("poster.png"))
    .expect("poster");
    fs::write(heat.join("fanart.jpg"), "not an image").expect("fanart");
    f.scan(5).await;
    let heat_id = ItemId::from_key(
        ItemKind::Movie,
        &heat.join("Heat (1995).mp4").to_string_lossy(),
        DATA_DIR,
        PathCase::Sensitive,
    )
    .expect("id");
    let facts = async || {
        let item = f
            .database
            .items()
            .get(heat_id)
            .await
            .expect("reads")
            .expect("stored");
        let mut found: Vec<(ImageType, i32, i32, Option<String>)> = item
            .images
            .into_iter()
            .map(|image| (image.kind, image.width, image.height, image.blurhash))
            .collect();
        found.sort();
        found
    };
    let first = facts().await;
    assert_eq!(first.len(), 2);
    let (kind, width, height, hash) = &first[0];
    assert_eq!((*kind, *width, *height), (ImageType::Primary, 300, 450));
    assert!(
        hash.as_deref().is_some_and(|hash| hash.len() > 6),
        "{hash:?}"
    );
    assert_eq!(
        first[1],
        (ImageType::Backdrop, 0, 0, Some(String::new())),
        "an unreadable file is marked as tried"
    );
    // Same size and time, other content: only a reread would notice.
    let poster = heat.join("poster.png");
    let modified = fs::metadata(&poster)
        .and_then(|meta| meta.modified())
        .expect("time");
    let size = fs::metadata(&poster).expect("size").len();
    fs::write(&poster, vec![0; usize::try_from(size).expect("small")]).expect("overwrite");
    fs::File::options()
        .write(true)
        .open(&poster)
        .expect("opens")
        .set_modified(modified)
        .expect("touch");
    assert_eq!(f.scan(6).await.rows_written, 0, "nothing read again");
    assert_eq!(facts().await, first);
}

#[foxden_test_database::test]
async fn uploads_outlive_scans_and_win_over_folder_artwork(pool: PgPool) {
    let f = Fixture::new(pool).await;
    let heat = f.media().join("Heat (1995)");
    fs::write(heat.join("poster.jpg"), "image").expect("poster");
    fs::write(heat.join("fanart.jpg"), "image").expect("fanart");
    f.scan(5).await;
    let heat_id = ItemId::from_key(
        ItemKind::Movie,
        &heat.join("Heat (1995).mp4").to_string_lossy(),
        DATA_DIR,
        PathCase::Sensitive,
    )
    .expect("id");
    let mut item = f
        .database
        .items()
        .get(heat_id)
        .await
        .expect("reads")
        .expect("stored");
    let uploaded = |kind, path: &str| foxden_core::ItemImage {
        source: ImageSource::Uploaded,
        ..foxden_core::ItemImage::new(kind, path.to_owned(), None)
    };
    item.images.retain(|image| image.kind != ImageType::Primary);
    item.images
        .push(uploaded(ImageType::Primary, "/data/metadata/primary.png"));
    item.images
        .push(uploaded(ImageType::Backdrop, "/data/metadata/backdrop.png"));
    f.database.items().save_images(&item).await.expect("saves");
    f.scan(6).await;
    let stored = f
        .database
        .items()
        .get(heat_id)
        .await
        .expect("reads")
        .expect("stored");
    let mut found: Vec<(ImageType, ImageSource)> = stored
        .images
        .iter()
        .map(|image| (image.kind, image.source))
        .collect();
    found.sort();
    assert_eq!(
        found,
        [
            (ImageType::Primary, ImageSource::Uploaded),
            (ImageType::Backdrop, ImageSource::Folder),
            (ImageType::Backdrop, ImageSource::Uploaded),
        ],
        "the upload wins its kind; backdrops add up"
    );
}

#[foxden_test_database::test]
async fn hidden_artwork_stays_hidden(pool: PgPool) {
    let f = Fixture::new(pool).await;
    let heat = f.media().join("Heat (1995)");
    fs::write(heat.join("poster.jpg"), "image").expect("poster");
    fs::write(heat.join("fanart.jpg"), "image").expect("fanart");
    f.scan(5).await;
    let heat_id = ItemId::from_key(
        ItemKind::Movie,
        &heat.join("Heat (1995).mp4").to_string_lossy(),
        DATA_DIR,
        PathCase::Sensitive,
    )
    .expect("id");
    let mut item = f
        .database
        .items()
        .get(heat_id)
        .await
        .expect("reads")
        .expect("stored");
    let poster = item
        .images
        .iter()
        .position(|image| image.kind == ImageType::Primary)
        .expect("a poster");
    let image = item.images.remove(poster);
    item.hidden_images.push(foxden_core::HiddenImage {
        kind: image.kind,
        path: image.path,
    });
    f.database.items().save_images(&item).await.expect("saves");
    let report = f.scan(6).await;
    assert_eq!(report.rows_written, 0, "nothing to change");
    let stored = f
        .database
        .items()
        .get(heat_id)
        .await
        .expect("reads")
        .expect("stored");
    let kinds: Vec<ImageType> = stored.images.iter().map(|image| image.kind).collect();
    assert_eq!(kinds, [ImageType::Backdrop], "the poster stays hidden");
    assert_eq!(stored.hidden_images.len(), 1);
}

fn local_providers() -> Vec<std::sync::Arc<dyn foxden_library::build::LocalMetadataProvider>> {
    vec![std::sync::Arc::new(foxden_library::build::NfoProvider)]
}

#[foxden_test_database::test]
async fn playlist_files_become_playlists_of_their_entries(pool: PgPool) {
    let mut f = Fixture::new(pool).await;
    let music = f.dir.path().join("music");
    let album = music.join("Flac Artist/Flac Album");
    fs::create_dir_all(&album).expect("folder");
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/media/cover.flac");
    let first = album.join("01 - One.flac");
    let second = album.join("02 - Two.flac");
    fs::copy(&source, &first).expect("copy");
    fs::copy(&source, &second).expect("copy");
    let playlist = music.join("Road Trip.m3u");
    let text = format!(
        "#EXTM3U\n#EXTINF:10,Two\nFlac Artist/Flac Album/02 - Two.flac\n{}\nmissing.flac\n{}\n",
        first.display(),
        source.display(),
    );
    fs::write(&playlist, text).expect("playlist");
    let mut options = LibraryOptions::default();
    options
        .path_infos
        .push(MediaPathInfo::new(&music.to_string_lossy()));
    f.library = Library {
        id: ItemId::from_uuid(uuid::Uuid::from_u128(8)),
        name: "Music".to_owned(),
        library_type: Some(LibraryType::Music),
        options,
    };
    f.database
        .libraries()
        .insert(&f.library)
        .await
        .expect("library row");
    f.scan(5).await;
    let id_of = |kind: ItemKind, path: &Path| {
        ItemId::from_key(kind, &path.to_string_lossy(), DATA_DIR, PathCase::Sensitive).expect("id")
    };
    let playlist_id = id_of(ItemKind::Playlist, &playlist);
    let items = f.database.items();
    let stored = items
        .get(playlist_id)
        .await
        .expect("reads")
        .expect("a playlist");
    assert_eq!(stored.names.name, "Road Trip");
    assert!(stored.is_folder);
    assert_eq!(stored.media_type, Some(MediaType::Audio));
    assert_eq!(
        stored.links.parent_id,
        Some(f.library.id),
        "beside the artists"
    );
    let changed = foxden_library::scan::link_playlist_files(&f.database)
        .await
        .expect("links");
    assert_eq!(changed, 1);
    assert_eq!(
        f.database
            .linked_children()
            .children(playlist_id)
            .await
            .expect("reads"),
        [
            id_of(ItemKind::Audio, &second),
            id_of(ItemKind::Audio, &first)
        ],
        "in the file's order; missing and outside files left out"
    );
    let access = f
        .database
        .playlist_access()
        .get(playlist_id)
        .await
        .expect("reads")
        .expect("access");
    assert!(access.open_access, "every user's");
    let report = f.scan(6).await;
    assert_eq!(report.rows_written, 0, "unchanged rescan: {report:?}");
    let again = foxden_library::scan::link_playlist_files(&f.database)
        .await
        .expect("links");
    assert_eq!(again, 0, "the same entries");
}

/// `source`, a FLAC file, with its Vorbis comments replaced by `tags`.
fn retagged_flac(source: &Path, tags: &[(&str, &str)]) -> Vec<u8> {
    let bytes = fs::read(source).expect("fixture");
    assert_eq!(bytes.get(..4), Some(&b"fLaC"[..]), "a FLAC file");
    let mut blocks: Vec<(u8, &[u8])> = Vec::new();
    let mut at = 4;
    loop {
        let header = &bytes[at..at + 4];
        let last = header[0] & 0x80 != 0;
        let kind = header[0] & 0x7f;
        let length =
            usize::from(header[1]) << 16 | usize::from(header[2]) << 8 | usize::from(header[3]);
        if kind != 4 {
            blocks.push((kind, &bytes[at + 4..at + 4 + length]));
        }
        at += 4 + length;
        if last {
            break;
        }
    }
    let mut comments = Vec::new();
    let vendor = b"foxden test";
    comments.extend_from_slice(&u32::try_from(vendor.len()).expect("short").to_le_bytes());
    comments.extend_from_slice(vendor);
    comments.extend_from_slice(&u32::try_from(tags.len()).expect("few").to_le_bytes());
    for (key, value) in tags {
        let field = format!("{key}={value}");
        comments.extend_from_slice(&u32::try_from(field.len()).expect("short").to_le_bytes());
        comments.extend_from_slice(field.as_bytes());
    }
    blocks.insert(1, (4, &comments));
    let mut written = b"fLaC".to_vec();
    let count = blocks.len();
    for (index, (kind, body)) in blocks.into_iter().enumerate() {
        let last = if index + 1 == count { 0x80 } else { 0 };
        let length = u32::try_from(body.len()).expect("a block").to_be_bytes();
        written.push(last | kind);
        written.extend_from_slice(&length[1..]);
        written.extend_from_slice(body);
    }
    written.extend_from_slice(&bytes[at..]);
    written
}

/// P23.8q: the discs of an album whose tags all say disc 1, and whose
/// album tags differ by a "(DiscN)" suffix, are numbered by their
/// folders and named once.
#[foxden_test_database::test]
async fn disc_folders_number_badly_tagged_discs(pool: PgPool) {
    let mut f = Fixture::new(pool).await;
    let music = f.dir.path().join("music");
    // Named unlike its tags, so that the name is the tags'.
    let album = music.join("Tone Maker - Tones [FLAC]");
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/media/cover.flac");
    let mut tracks = Vec::new();
    for disc in 1..=2 {
        let folder = album.join(format!("Disc {disc}"));
        fs::create_dir_all(&folder).expect("folder");
        let path = folder.join("01 - Tone.flac");
        let album_tag = format!("Tones (Disc{disc})");
        let tags = [
            ("TITLE", "Tone"),
            ("ALBUM", album_tag.as_str()),
            ("ALBUMARTIST", "Tone Maker"),
            ("TRACKNUMBER", "1"),
            ("DISCNUMBER", "1"),
        ];
        fs::write(&path, retagged_flac(&source, &tags)).expect("written");
        tracks.push(path);
    }
    let mut options = LibraryOptions::default();
    options
        .path_infos
        .push(MediaPathInfo::new(&music.to_string_lossy()));
    f.library = Library {
        id: ItemId::from_uuid(uuid::Uuid::from_u128(9)),
        name: "Music".to_owned(),
        library_type: Some(LibraryType::Music),
        options,
    };
    f.database
        .libraries()
        .insert(&f.library)
        .await
        .expect("library row");
    f.scan(5).await;
    let items = f.database.items();
    let mut discs = Vec::new();
    for path in &tracks {
        let id = ItemId::from_key(
            ItemKind::Audio,
            &path.to_string_lossy(),
            DATA_DIR,
            PathCase::Sensitive,
        )
        .expect("id");
        let track = items.get(id).await.expect("reads").expect("track");
        assert_eq!(
            track.audio.and_then(|audio| audio.album).as_deref(),
            Some("Tones"),
            "the suffix dropped"
        );
        discs.push(track.parent_index_number);
    }
    assert_eq!(discs, [Some(1), Some(2)], "numbered by their folders");
    let album_id = ItemId::from_key(
        ItemKind::MusicAlbum,
        &album.to_string_lossy(),
        DATA_DIR,
        PathCase::Sensitive,
    )
    .expect("id");
    let album_item = items.get(album_id).await.expect("reads").expect("album");
    assert_eq!(album_item.names.name, "Tones");
}

/// ADR 0080: files named as the movie's with ` - {name}` at the end are
/// its other versions: `Video` items it owns, named so, probed with
/// their own sidecars, kept by an unchanged rescan and removed with
/// their file.
#[foxden_test_database::test]
async fn versions_are_owned_videos_probed_on_their_own(pool: PgPool) {
    let fixture = Fixture::new(pool).await;
    let folder = fixture.media().join("Heat (1995)");
    let clips = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/media");
    fs::copy(
        clips.join("h264_aac.mp4"),
        folder.join("Heat (1995) - 2160p.mp4"),
    )
    .expect("copy");
    fs::copy(
        clips.join("h264_aac_subs.mkv"),
        folder.join("Heat (1995) - Dub.mkv"),
    )
    .expect("copy");
    fs::write(
        folder.join("Heat (1995) - Dub.en.srt"),
        "1\n00:00:00,000 --> 00:00:01,000\nHi\n",
    )
    .expect("subtitle");
    fixture.scan(0).await;
    let heat = fixture.stored_file("Heat (1995).mp4").await;
    assert_eq!(heat.names.name, "Heat", "the NFO's, as before");
    let versions = fixture
        .database
        .items()
        .versions_of(&[heat.id])
        .await
        .expect("versions");
    let names: Vec<(&str, ItemKind, bool)> = versions
        .iter()
        .map(|version| {
            (
                version.names.name.as_str(),
                version.kind,
                version.is_version(),
            )
        })
        .collect();
    assert_eq!(
        names,
        [
            ("2160p", ItemKind::Video, true),
            ("Dub", ItemKind::Video, true)
        ]
    );
    let dub = &versions[1];
    assert_eq!(dub.links.parent_id, None, "no parent: hidden from lists");
    let media = fixture
        .database
        .items()
        .media_of(&[dub.id])
        .await
        .expect("media");
    let streams = &media[&dub.id].streams;
    assert!(
        streams.iter().any(|stream| stream.is_external
            && stream
                .path
                .as_deref()
                .is_some_and(|path| path.ends_with("Dub.en.srt"))),
        "the version's own subtitle: {streams:?}"
    );
    assert!(dub.run_time_ticks.is_some(), "probed as a file of its own");
    assert!(
        !fixture
            .kinds()
            .await
            .iter()
            .any(|kind| kind.starts_with("Movie Heat (1995) -")),
        "no movie per version file"
    );

    let before = fixture.row_versions().await;
    fixture.scan(100).await;
    assert_eq!(
        fixture.row_versions().await,
        before,
        "an unchanged rescan writes nothing"
    );

    fs::remove_file(folder.join("Heat (1995) - 2160p.mp4")).expect("remove");
    let report = fixture.scan(200).await;
    assert_eq!(report.removed, 1, "the version, not the movie");
    let left = fixture
        .database
        .items()
        .versions_of(&[heat.id])
        .await
        .expect("versions");
    assert_eq!(left.len(), 1, "the dub is left");
}
