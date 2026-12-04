//! NFOs on a scan: read, merged against the stored item, skipped when
//! unchanged.

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;
use std::time::SystemTime;

use chrono::DateTime;
use chrono::TimeZone;
use chrono::Utc;
use jf_core::Item;
use jf_core::ItemKind;
use jf_core::Library;
use jf_core::LibraryOptions;
use jf_core::LibraryType;
use jf_core::MetadataField;
use jf_core::PathCase;
use jf_library::build::BuildContext;
use jf_library::build::LocalMetadataOptions;
use jf_library::build::ScannedItem;
use jf_library::build::SortSettings;
use jf_library::metadata::PersonIds;
use jf_library::walk::WalkOptions;
use tempfile::TempDir;

const DATA_DIR: &str = "/var/lib/jellyfin";

const MOVIE_NFO: &str = "<movie><title>Heat</title><year>1995</year><plot>A heist.</plot>\
    <genre>Crime</genre><uniqueid type=\"tmdb\">949</uniqueid>\
    <actor><name>Al Pacino</name><role>Vincent Hanna</role></actor></movie>";

fn time(seconds: i64) -> DateTime<Utc> {
    Utc.timestamp_opt(1_700_000_000 + seconds, 0)
        .single()
        .expect("time")
}

struct Scan {
    _dir: TempDir,
    root: PathBuf,
    library: Library,
}

impl Scan {
    fn new(library_type: LibraryType, files: &[(&str, &str)]) -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().join("media");
        for (relative, content) in files {
            let path = root.join(relative);
            fs::create_dir_all(path.parent().expect("parent")).expect("folder");
            fs::write(&path, content).expect("file");
        }
        let library = Library {
            id: jf_core::ItemId::from_uuid(uuid::Uuid::from_u128(7)),
            name: "Library".to_owned(),
            library_type: Some(library_type),
            options: LibraryOptions::default(),
        };
        Self {
            _dir: dir,
            root,
            library,
        }
    }

    /// Sets a file's modification time (seconds after the test epoch).
    fn touch(&self, relative: &str, seconds: i64) {
        let file = fs::File::options()
            .write(true)
            .open(self.root.join(relative))
            .expect("open");
        let at = SystemTime::UNIX_EPOCH
            + Duration::from_secs(u64::try_from(1_700_000_000 + seconds).expect("positive"));
        file.set_modified(at).expect("set time");
    }

    async fn run(&self, stored: &HashMap<jf_core::ItemId, Item>, now: i64) -> Vec<ScannedItem> {
        let tree = jf_library::walk::walk(&self.root, WalkOptions::default())
            .await
            .expect("walk");
        let sort = SortSettings::default();
        let context = BuildContext {
            data_dir: Path::new(DATA_DIR),
            path_case: PathCase::Sensitive,
            sort: &sort,
            library: &self.library,
            now: time(now),
        };
        let mut items = jf_library::build::library_items(&context, &[tree]);
        let options = LocalMetadataOptions {
            person_ids: PersonIds {
                data_dir: Path::new(DATA_DIR),
                path_case: PathCase::Insensitive,
            },
            parallelism: 4,
            now: time(now),
        };
        jf_library::build::apply_local_metadata(&mut items, stored, &options).await;
        jf_library::build::assign_keys(&mut items, &context);
        items
    }
}

fn find(items: &[ScannedItem], kind: ItemKind) -> &Item {
    &items
        .iter()
        .find(|scanned| scanned.item.kind == kind)
        .expect("item")
        .item
}

fn stored(items: &[ScannedItem]) -> HashMap<jf_core::ItemId, Item> {
    items
        .iter()
        .map(|scanned| (scanned.item.id, scanned.item.clone()))
        .collect()
}

#[tokio::test]
async fn a_new_movie_takes_its_nfo() {
    let scan = Scan::new(
        LibraryType::Movies,
        &[
            ("Heat (1995)/Heat (1995).mkv", "x"),
            ("Heat (1995)/Heat (1995).nfo", MOVIE_NFO),
        ],
    );
    let items = scan.run(&HashMap::new(), 100).await;
    let movie = find(&items, ItemKind::Movie);
    assert_eq!(movie.overview.as_deref(), Some("A heist."), "plot");
    assert_eq!(movie.values.genres, ["Crime"], "genres");
    assert_eq!(movie.provider_ids.get("Tmdb"), Some("949"), "uniqueid");
    assert_eq!(movie.user_data_key, "949", "keys follow the NFO ids");
    assert_eq!(movie.people.len(), 1, "cast");
    assert_eq!(
        movie.people[0].role.as_deref(),
        Some("Vincent Hanna"),
        "role"
    );
    assert_eq!(
        movie.dates.date_last_refreshed,
        Some(time(100)),
        "refreshed now"
    );
}

#[tokio::test]
async fn an_unchanged_nfo_is_not_read_again() {
    let scan = Scan::new(
        LibraryType::Movies,
        &[
            ("Heat (1995)/Heat (1995).mkv", "x"),
            ("Heat (1995)/Heat (1995).nfo", MOVIE_NFO),
        ],
    );
    scan.touch("Heat (1995)/Heat (1995).nfo", 50);
    let first = scan.run(&HashMap::new(), 100).await;
    let mut previous = stored(&first);
    let movie_id = find(&first, ItemKind::Movie).id;
    let edited = previous.get_mut(&movie_id).expect("stored movie");
    edited.overview = Some("Edited by the user.".to_owned());
    let second = scan.run(&previous, 200).await;
    let movie = find(&second, ItemKind::Movie);
    assert_eq!(
        movie.overview.as_deref(),
        Some("Edited by the user."),
        "stored values kept"
    );
    assert_eq!(
        movie.dates.date_last_refreshed,
        Some(time(100)),
        "not refreshed"
    );
    assert_eq!(movie, &previous[&movie_id], "nothing changes");
}

#[tokio::test]
async fn a_newer_nfo_merges_around_locked_fields() {
    let scan = Scan::new(
        LibraryType::Movies,
        &[
            ("Heat (1995)/Heat (1995).mkv", "x"),
            ("Heat (1995)/Heat (1995).nfo", MOVIE_NFO),
        ],
    );
    scan.touch("Heat (1995)/Heat (1995).nfo", 50);
    let first = scan.run(&HashMap::new(), 100).await;
    let mut previous = stored(&first);
    let movie_id = find(&first, ItemKind::Movie).id;
    let edited = previous.get_mut(&movie_id).expect("stored movie");
    edited.overview = Some("Mine.".to_owned());
    edited.metadata.locked_fields = vec![MetadataField::Overview];
    fs::write(
        scan.root.join("Heat (1995)/Heat (1995).nfo"),
        MOVIE_NFO.replace(
            "<title>Heat</title>",
            "<title>Heat (Director's Cut)</title>",
        ),
    )
    .expect("rewrite");
    scan.touch("Heat (1995)/Heat (1995).nfo", 150);
    let second = scan.run(&previous, 200).await;
    let movie = find(&second, ItemKind::Movie);
    assert_eq!(movie.names.name, "Heat (Director's Cut)", "new title");
    assert_eq!(
        movie.overview.as_deref(),
        Some("Mine."),
        "locked overview kept"
    );
    assert_eq!(
        movie.metadata.locked_fields,
        [MetadataField::Overview],
        "the lock is kept too"
    );
    assert_eq!(
        movie.dates.date_last_refreshed,
        Some(time(200)),
        "refreshed"
    );
}

#[tokio::test]
async fn episode_nfo_numbers_win() {
    let scan = Scan::new(
        LibraryType::TvShows,
        &[
            ("Show/Season 01/S01E05 Five.mkv", "x"),
            (
                "Show/Season 01/S01E05 Five.nfo",
                "<episodedetails><title>Absolute 30</title><season>2</season><episode>30</episode></episodedetails>",
            ),
        ],
    );
    let items = scan.run(&HashMap::new(), 100).await;
    let episode = find(&items, ItemKind::Episode);
    assert_eq!(
        (episode.parent_index_number, episode.index_number),
        (Some(2), Some(30)),
        "the NFO's numbers (PLAN section 1)"
    );
    assert_eq!(
        episode.names.sort_name, "002 - 0030 - Absolute 30",
        "keys after the merge"
    );
}
