//! NFOs on a scan: read, merged against the stored item, skipped when
//! unchanged.

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use std::time::SystemTime;

use chrono::DateTime;
use chrono::TimeZone;
use chrono::Utc;
use foxden_core::Item;
use foxden_core::ItemKind;
use foxden_core::Library;
use foxden_core::LibraryOptions;
use foxden_core::LibraryType;
use foxden_core::MetadataField;
use foxden_core::MetadataRefreshMode;
use foxden_core::PathCase;
use foxden_core::RefreshOptions;
use foxden_library::build::BuildContext;
use foxden_library::build::LocalMetadata;
use foxden_library::build::LocalMetadataOptions;
use foxden_library::build::LocalMetadataProvider;
use foxden_library::build::NfoProvider;
use foxden_library::build::RefreshScope;
use foxden_library::build::RefreshTargets;
use foxden_library::build::ScannedItem;
use foxden_library::build::SeriesNfoSeasonProvider;
use foxden_library::build::SortSettings;
use foxden_library::metadata::PersonIds;
use foxden_library::walk::WalkOptions;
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
    /// The local providers in registration order (the NFO readers).
    providers: Vec<Arc<dyn LocalMetadataProvider>>,
    /// Whether the files' write times come from the walk (else each is
    /// looked up).
    walked: bool,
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
            id: foxden_core::ItemId::from_uuid(uuid::Uuid::from_u128(7)),
            name: "Library".to_owned(),
            library_type: Some(library_type),
            options: LibraryOptions::default(),
        };
        Self {
            _dir: dir,
            root,
            library,
            providers: vec![Arc::new(NfoProvider), Arc::new(SeriesNfoSeasonProvider)],
            walked: true,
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

    async fn run(&self, stored: &HashMap<foxden_core::ItemId, Item>, now: i64) -> Vec<ScannedItem> {
        self.refresh(stored, now, None).await
    }

    /// `run` as a metadata refresh of `scope` would.
    async fn refresh(
        &self,
        stored: &HashMap<foxden_core::ItemId, Item>,
        now: i64,
        scope: Option<&RefreshScope>,
    ) -> Vec<ScannedItem> {
        let tree = foxden_library::walk::walk(&self.root, WalkOptions::default())
            .await
            .expect("walk");
        let sort = SortSettings::default();
        let context = BuildContext {
            data_dir: Path::new(DATA_DIR),
            path_case: PathCase::Sensitive,
            sort: &sort,
            library: &self.library,
            now: time(now),
            content_types: &[],
            metadata_language: "",
        };
        let trees = [tree];
        let mut items = foxden_library::build::library_items(&context, &trees);
        let scopes: Vec<RefreshScope> = scope.into_iter().copied().collect();
        let refresh = RefreshTargets::of(
            &scopes,
            &items,
            self.library.options.automatic_refresh_interval_days,
        );
        let providers = foxden_library::build::ordered(
            &self.providers,
            self.library.options.local_metadata_reader_order.as_deref(),
        );
        let options = LocalMetadataOptions {
            providers: &providers,
            person_ids: PersonIds {
                data_dir: Path::new(DATA_DIR),
                path_case: PathCase::Insensitive,
            },
            permits: &foxden_library::IoPermits::new(4),
            now: time(now),
            refresh: &refresh,
            walked: if self.walked { &trees } else { &[] },
        };
        foxden_library::build::apply_local_metadata(&mut items, stored, &options).await;
        foxden_library::build::assign_keys(&mut items, &context);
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

fn stored(items: &[ScannedItem]) -> HashMap<foxden_core::ItemId, Item> {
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
async fn an_nfo_trailer_is_kept_as_a_remote_trailer() {
    let nfo = "<movie><title>Paper Moons</title>\
        <trailer>plugin://plugin.video.youtube/play/?video_id=abc123</trailer></movie>";
    let scan = Scan::new(
        LibraryType::Movies,
        &[
            ("Paper Moons (2021)/Paper Moons (2021).mkv", "x"),
            ("Paper Moons (2021)/movie.nfo", nfo),
        ],
    );
    let items = scan.run(&HashMap::new(), 100).await;
    let movie = find(&items, ItemKind::Movie);
    let urls: Vec<String> = movie
        .remote_trailers()
        .into_iter()
        .map(|trailer| trailer.url)
        .collect();
    assert_eq!(urls, ["https://www.youtube.com/watch?v=abc123"]);
}

/// `<aspectratio>` is stored (Jellyfin reads it, then its merge drops
/// it), and kept when a newer NFO has none.
#[tokio::test]
async fn an_nfo_aspect_ratio_is_kept() {
    let nfo = "<movie><title>Paper Moons</title><aspectratio>2.39:1</aspectratio></movie>";
    let scan = Scan::new(
        LibraryType::Movies,
        &[
            ("Paper Moons (2021)/Paper Moons (2021).mkv", "x"),
            ("Paper Moons (2021)/movie.nfo", nfo),
        ],
    );
    scan.touch("Paper Moons (2021)/movie.nfo", 50);
    let first = scan.run(&HashMap::new(), 100).await;
    let movie = find(&first, ItemKind::Movie);
    assert_eq!(movie.aspect_ratio.as_deref(), Some("2.39:1"), "read");
    fs::write(
        scan.root.join("Paper Moons (2021)/movie.nfo"),
        "<movie><title>Paper Moons</title></movie>",
    )
    .expect("rewrite");
    scan.touch("Paper Moons (2021)/movie.nfo", 150);
    let second = scan.run(&stored(&first), 200).await;
    let movie = find(&second, ItemKind::Movie);
    assert_eq!(
        movie.aspect_ratio.as_deref(),
        Some("2.39:1"),
        "an NFO without one keeps the stored one"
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
async fn write_times_the_walk_did_not_see_are_looked_up() {
    let mut scan = Scan::new(
        LibraryType::Movies,
        &[
            ("Heat (1995)/Heat (1995).mkv", "x"),
            ("Heat (1995)/Heat (1995).nfo", MOVIE_NFO),
        ],
    );
    scan.walked = false;
    scan.touch("Heat (1995)/Heat (1995).nfo", 50);
    let first = scan.run(&HashMap::new(), 100).await;
    let previous = stored(&first);
    let refreshed = |items: &[ScannedItem]| find(items, ItemKind::Movie).dates.date_last_refreshed;
    assert_eq!(refreshed(&first), Some(time(100)), "a new item reads it");
    let second = scan.run(&previous, 200).await;
    assert_eq!(refreshed(&second), Some(time(100)), "unchanged: not read");
    scan.touch("Heat (1995)/Heat (1995).nfo", 150);
    let third = scan.run(&previous, 200).await;
    assert_eq!(refreshed(&third), Some(time(200)), "newer: read again");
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
        "the NFO's numbers (docs/architecture.md section 1)"
    );
    assert_eq!(
        episode.names.sort_name, "002 - 0030 - Absolute 30",
        "keys after the merge"
    );
}

#[tokio::test]
async fn seasons_take_their_names_from_the_series_nfo() {
    let scan = Scan::new(
        LibraryType::TvShows,
        &[
            (
                "Show/tvshow.nfo",
                "<tvshow><title>Show</title><namedseason number=\"1\">Spring</namedseason>\
                 <namedseason number=\"2\">Summer</namedseason></tvshow>",
            ),
            ("Show/Season 01/S01E01 One.mkv", "x"),
            ("Show/Season 02/S02E01 One.mkv", "x"),
            (
                "Show/Season 02/season.nfo",
                "<season><title>Own Title</title></season>",
            ),
            ("Show/Season 03/S03E01 One.mkv", "x"),
        ],
    );
    let items = scan.run(&HashMap::new(), 100).await;
    let mut names = Vec::new();
    for scanned in &items {
        if scanned.item.kind == ItemKind::Season {
            names.push((scanned.item.index_number, scanned.item.names.name.clone()));
        }
    }
    names.sort();
    assert_eq!(
        names,
        [
            (Some(1), "Spring".to_owned()),
            (Some(2), "Own Title".to_owned()),
            (Some(3), "Season 3".to_owned()),
        ],
        "season.nfo wins; no entry keeps the folder's name"
    );
}

fn movie_refresh(root: foxden_core::ItemId, options: RefreshOptions) -> RefreshScope {
    RefreshScope { root, options }
}

#[tokio::test]
async fn a_full_refresh_reads_an_unchanged_nfo_only_in_its_scope() {
    let scan = Scan::new(
        LibraryType::Movies,
        &[
            ("Heat (1995)/Heat (1995).mkv", "x"),
            ("Heat (1995)/Heat (1995).nfo", MOVIE_NFO),
            ("Ronin (1998)/Ronin (1998).mkv", "x"),
            (
                "Ronin (1998)/Ronin (1998).nfo",
                "<movie><title>Ronin</title><plot>A job.</plot></movie>",
            ),
        ],
    );
    scan.touch("Heat (1995)/Heat (1995).nfo", 50);
    scan.touch("Ronin (1998)/Ronin (1998).nfo", 50);
    let first = scan.run(&HashMap::new(), 100).await;
    let mut previous = stored(&first);
    for item in previous.values_mut() {
        if item.kind == ItemKind::Movie {
            item.overview = Some("Edited by the user.".to_owned());
        }
    }
    let heat = first
        .iter()
        .find(|scanned| scanned.item.names.name == "Heat")
        .expect("heat")
        .item
        .id;
    let options = RefreshOptions {
        metadata: MetadataRefreshMode::FullRefresh,
        ..RefreshOptions::default()
    };
    let second = scan
        .refresh(&previous, 200, Some(&movie_refresh(heat, options)))
        .await;
    for scanned in &second {
        let movie = &scanned.item;
        match movie.names.name.as_str() {
            "Heat" => {
                assert_eq!(movie.overview.as_deref(), Some("A heist."), "read again");
                assert_eq!(movie.dates.date_last_refreshed, Some(time(200)));
            }
            "Ronin" => {
                assert_eq!(movie.overview.as_deref(), Some("Edited by the user."));
                assert_eq!(movie.dates.date_last_refreshed, Some(time(100)));
            }
            _ => {}
        }
    }
}

#[tokio::test]
async fn a_default_refresh_reads_the_nfo_once_the_interval_has_passed() {
    let mut scan = Scan::new(
        LibraryType::Movies,
        &[
            ("Heat (1995)/Heat (1995).mkv", "x"),
            ("Heat (1995)/Heat (1995).nfo", MOVIE_NFO),
        ],
    );
    scan.touch("Heat (1995)/Heat (1995).nfo", 50);
    let first = scan.run(&HashMap::new(), 100).await;
    let mut previous = stored(&first);
    let heat = find(&first, ItemKind::Movie).id;
    previous.get_mut(&heat).expect("movie").overview = Some("Edited.".to_owned());
    let options = RefreshOptions {
        metadata: MetadataRefreshMode::Default,
        ..RefreshOptions::default()
    };
    let scope = movie_refresh(heat, options);
    let early = scan.refresh(&previous, 200, Some(&scope)).await;
    assert_eq!(
        find(&early, ItemKind::Movie).overview.as_deref(),
        Some("Edited."),
        "no interval set: not due"
    );
    scan.library.options.automatic_refresh_interval_days = 1;
    let day = 24 * 60 * 60;
    let soon = scan.refresh(&previous, 100 + day - 1, Some(&scope)).await;
    assert_eq!(
        find(&soon, ItemKind::Movie).overview.as_deref(),
        Some("Edited."),
        "not yet due"
    );
    let due = scan.refresh(&previous, 100 + day, Some(&scope)).await;
    assert_eq!(
        find(&due, ItemKind::Movie).overview.as_deref(),
        Some("A heist."),
        "due"
    );
}

#[tokio::test]
async fn replace_all_metadata_clears_what_the_nfo_lacks_but_keeps_locked_fields() {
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
    let heat = find(&first, ItemKind::Movie).id;
    let edited = previous.get_mut(&heat).expect("movie");
    edited.overview = Some("Mine.".to_owned());
    edited.values.studios = vec!["Added by hand".to_owned()];
    edited.values.tags = vec!["Locked tag".to_owned()];
    edited.metadata.locked_fields = vec![MetadataField::Overview, MetadataField::Tags];
    let merge = RefreshOptions {
        metadata: MetadataRefreshMode::FullRefresh,
        ..RefreshOptions::default()
    };
    let merged = scan
        .refresh(&previous, 200, Some(&movie_refresh(heat, merge)))
        .await;
    assert_eq!(
        find(&merged, ItemKind::Movie).values.studios,
        ["Added by hand"],
        "a plain full refresh fills around what is there"
    );
    let replace = RefreshOptions {
        replace_all_metadata: true,
        ..merge
    };
    let replaced = scan
        .refresh(&previous, 300, Some(&movie_refresh(heat, replace)))
        .await;
    let movie = find(&replaced, ItemKind::Movie);
    assert!(
        movie.values.studios.is_empty(),
        "{:?}",
        movie.values.studios
    );
    assert_eq!(movie.overview.as_deref(), Some("Mine."), "locked");
    assert_eq!(movie.values.tags, ["Locked tag"], "locked");
    assert_eq!(movie.values.genres, ["Crime"], "from the NFO");
    assert_eq!(movie.names.name, "Heat");
    assert_eq!(movie.dates.date_last_refreshed, Some(time(300)));
}

/// A second local source: `<media file>.txt` holds an overview; an empty
/// file has no metadata.
struct TextProvider;

impl LocalMetadataProvider for TextProvider {
    fn name(&self) -> &str {
        "Text"
    }

    fn source(&self, item: &ScannedItem) -> Option<PathBuf> {
        let path = item.item.path.as_ref()?;
        (item.item.kind == ItemKind::Movie).then(|| PathBuf::from(format!("{path}.txt")))
    }

    fn read(&self, _item: &Item, document: &str) -> Option<LocalMetadata> {
        let overview = document.trim();
        (!overview.is_empty()).then(|| {
            let mut local = LocalMetadata::default();
            local.metadata.overview = Some(overview.to_owned());
            local
        })
    }
}

#[tokio::test]
async fn the_first_provider_with_metadata_wins() {
    let mut scan = Scan::new(
        LibraryType::Movies,
        &[
            ("Heat (1995)/Heat (1995).mkv", "x"),
            ("Heat (1995)/Heat (1995).nfo", MOVIE_NFO),
            ("Heat (1995)/Heat (1995).mkv.txt", "From the text file."),
        ],
    );
    let overview = async |scan: &Scan| {
        let items = scan.run(&HashMap::new(), 100).await;
        find(&items, ItemKind::Movie).overview.clone()
    };
    scan.providers = vec![Arc::new(NfoProvider), Arc::new(TextProvider)];
    assert_eq!(
        overview(&scan).await.as_deref(),
        Some("A heist."),
        "registration order without a reader order"
    );
    scan.library.options.local_metadata_reader_order = Some(vec!["Text".to_owned()]);
    assert_eq!(
        overview(&scan).await.as_deref(),
        Some("From the text file."),
        "a listed reader runs first"
    );
    fs::write(scan.root.join("Heat (1995)/Heat (1995).mkv.txt"), "").expect("empty");
    assert_eq!(
        overview(&scan).await.as_deref(),
        Some("A heist."),
        "no metadata there: the next provider's"
    );
}

#[tokio::test]
async fn a_changed_lower_source_rereads_the_first() {
    let mut scan = Scan::new(
        LibraryType::Movies,
        &[
            ("Heat (1995)/Heat (1995).mkv", "x"),
            ("Heat (1995)/Heat (1995).nfo", MOVIE_NFO),
            ("Heat (1995)/Heat (1995).mkv.txt", "From the text file."),
        ],
    );
    scan.providers = vec![Arc::new(NfoProvider), Arc::new(TextProvider)];
    scan.touch("Heat (1995)/Heat (1995).nfo", 50);
    scan.touch("Heat (1995)/Heat (1995).mkv.txt", 50);
    let first = scan.run(&HashMap::new(), 100).await;
    let mut previous = stored(&first);
    let heat = find(&first, ItemKind::Movie).id;
    previous.get_mut(&heat).expect("movie").overview = Some("Edited.".to_owned());
    let unchanged = scan.run(&previous, 200).await;
    assert_eq!(
        find(&unchanged, ItemKind::Movie).overview.as_deref(),
        Some("Edited."),
        "nothing changed"
    );
    scan.touch("Heat (1995)/Heat (1995).mkv.txt", 150);
    let changed = scan.run(&previous, 200).await;
    assert_eq!(
        find(&changed, ItemKind::Movie).overview.as_deref(),
        Some("A heist."),
        "the text file changed, the NFO (first) is read"
    );
}
