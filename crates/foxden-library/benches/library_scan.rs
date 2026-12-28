//! Synthetic-library scan benchmark (docs/architecture.md section 3.3): a first scan and an
//! unchanged rescan of a movies, a TV and a music library holding 2000
//! movies (half with NFOs), 2000 episodes and 1000 tracks of tiny files.
//!
//! Needs `DATABASE_URL` (a PostgreSQL role that may create databases); it
//! makes and drops its own database. Without it the benchmark is skipped.

use std::fs;
use std::path::Path;
use std::str::FromStr;
use std::time::Duration;
use std::time::Instant;

use chrono::Utc;
use criterion::Criterion;
use criterion::criterion_group;
use criterion::criterion_main;
use foxden_core::ItemId;
use foxden_core::Library;
use foxden_core::LibraryOptions;
use foxden_core::LibraryType;
use foxden_core::MediaPathInfo;
use foxden_core::PathCase;
use foxden_core::TrickplayStore;
use foxden_db::Database;
use foxden_library::IoPermits;
use foxden_library::build::ChapterSettings;
use foxden_library::build::SortSettings;
use foxden_library::scan::ScanSettings;
use sqlx::Executor;
use sqlx::PgPool;
use sqlx::postgres::PgConnectOptions;
use tempfile::TempDir;

const DATABASE: &str = "foxden_bench_library_scan";

struct BenchLibrary {
    _media: TempDir,
    database: Database,
    pool: PgPool,
    libraries: Vec<Library>,
}

impl BenchLibrary {
    async fn new(url: &str) -> Self {
        let admin = PgPool::connect(url).await.expect("DATABASE_URL connects");
        admin
            .execute(concat!(
                "DROP DATABASE IF EXISTS ",
                "foxden_bench_library_scan"
            ))
            .await
            .expect("drop old bench database");
        admin
            .execute(concat!("CREATE DATABASE ", "foxden_bench_library_scan"))
            .await
            .expect("create bench database");
        let options = PgConnectOptions::from_str(url)
            .expect("URL parses")
            .database(DATABASE);
        let pool = PgPool::connect_with(options)
            .await
            .expect("bench database connects");
        let database = Database::from_pool(pool.clone())
            .await
            .expect("migrations apply");
        let media = tempfile::tempdir().expect("temp dir");
        let libraries = vec![
            library(
                1,
                "Movies",
                LibraryType::Movies,
                &write_movies(media.path()),
            ),
            library(2, "Shows", LibraryType::TvShows, &write_shows(media.path())),
            library(3, "Music", LibraryType::Music, &write_music(media.path())),
        ];
        Self {
            _media: media,
            database,
            pool,
            libraries,
        }
    }

    async fn scan_all(&self) -> u64 {
        self.scan(Order::OneAfterAnother).await
    }

    /// Scans the three libraries, one after another or side by side (as
    /// the coordinator does), sharing one budget of file operations.
    async fn scan(&self, order: Order) -> u64 {
        let sort = SortSettings {
            remove_words: ["the", "a", "an"].map(str::to_owned).to_vec(),
            ..SortSettings::default()
        };
        let settings = ScanSettings {
            data_dir: Path::new("/var/lib/jellyfin"),
            cache_dir: Path::new("/var/lib/jellyfin/cache"),
            trickplay: &TrickplayStore::in_folder(Path::new("/nonexistent/trickplay")),
            item_path_case: PathCase::Sensitive,
            person_path_case: PathCase::Insensitive,
            sort: &sort,
            permits: &IoPermits::new(8),
            now: Utc::now(),
            metadata_country_code: "US",
            metadata_language: "en",
            chapters: &ChapterSettings::default(),
            probe_hook: None,
            fallback_probe: None,
            local_providers: &local_providers(),
            content_types: &[],
            disabled_image_fetchers: &[],
            disc_folders: true,
            refresh: &[],
            folders: None,
        };
        let scan = async |library| {
            foxden_library::scan::scan_library(&self.database, library, &settings, &|_| {})
                .await
                .expect("scan")
                .rows_written
        };
        match order {
            Order::OneAfterAnother => {
                let mut written = 0;
                for library in &self.libraries {
                    written += scan(library).await;
                }
                written
            }
            Order::SideBySide => {
                let [movies, shows, music] = self.libraries.as_slice() else {
                    panic!("three libraries");
                };
                let (one, two, three) = tokio::join!(scan(movies), scan(shows), scan(music));
                one + two + three
            }
        }
    }

    async fn clear(&self) {
        self.pool
            .execute("TRUNCATE items, people, item_values CASCADE")
            .await
            .expect("truncate");
    }

    /// `iterations` first scans, each on an empty database (not timed).
    async fn first_scans(&self, iterations: u64) -> Duration {
        let mut total = Duration::ZERO;
        for _ in 0..iterations {
            self.clear().await;
            let start = Instant::now();
            self.scan_all().await;
            total += start.elapsed();
        }
        total
    }
}

/// How the libraries are scanned.
#[derive(Debug, Clone, Copy)]
enum Order {
    OneAfterAnother,
    SideBySide,
}

fn library(number: u128, name: &str, library_type: LibraryType, folder: &Path) -> Library {
    let mut options = LibraryOptions::default();
    options
        .path_infos
        .push(MediaPathInfo::new(&folder.to_string_lossy()));
    Library {
        id: ItemId::from_uuid(uuid::Uuid::from_u128(number)),
        name: name.to_owned(),
        library_type: Some(library_type),
        options,
    }
}

fn write(path: &Path, content: &str) {
    fs::create_dir_all(path.parent().expect("parent")).expect("folder");
    fs::write(path, content).expect("file");
}

fn write_movies(base: &Path) -> std::path::PathBuf {
    let root = base.join("movies");
    for number in 0..2000 {
        let name = format!("Movie {number:04} ({})", 1980 + number % 40);
        write(&root.join(&name).join(format!("{name}.mkv")), "x");
        if number % 2 == 0 {
            let nfo = format!(
                "<movie><title>Movie {number}</title><genre>Drama</genre>\
                 <uniqueid type=\"tmdb\">{number}</uniqueid><actor><name>Actor {}</name></actor></movie>",
                number % 100
            );
            write(&root.join(&name).join("movie.nfo"), &nfo);
        }
    }
    root
}

fn write_shows(base: &Path) -> std::path::PathBuf {
    let root = base.join("shows");
    for series in 0..50 {
        for season in 1..=4 {
            for episode in 1..=10 {
                let path = root
                    .join(format!("Show {series:02} {{tvdb-{series}}}"))
                    .join(format!("Season {season:02}"))
                    .join(format!("S{season:02}E{episode:02} Episode.mkv"));
                write(&path, "x");
            }
        }
    }
    root
}

fn write_music(base: &Path) -> std::path::PathBuf {
    let root = base.join("music");
    for artist in 0..50 {
        for album in 0..2 {
            for track in 1..=10 {
                let path = root
                    .join(format!("Artist {artist:02}"))
                    .join(format!("Album {album} (2001)"))
                    .join(format!("{track:02} - Track.mp3"));
                write(&path, "x");
            }
        }
    }
    root
}

fn scan_benchmarks(criterion: &mut Criterion) {
    let Ok(url) = std::env::var("DATABASE_URL") else {
        eprintln!("library_scan: DATABASE_URL is not set, skipped");
        return;
    };
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let bench = runtime.block_on(BenchLibrary::new(&url));
    let mut group = criterion.benchmark_group("library_scan_5000_items");
    group.sample_size(10);
    group.measurement_time(Duration::from_secs(30));
    group.bench_function("first_scan", |bencher| {
        bencher
            .to_async(&runtime)
            .iter_custom(|iterations| bench.first_scans(iterations));
    });
    runtime.block_on(bench.scan_all());
    let written = runtime.block_on(bench.scan_all());
    assert_eq!(written, 0, "an unchanged rescan writes no rows");
    group.bench_function("unchanged_rescan", |bencher| {
        bencher.to_async(&runtime).iter(|| bench.scan_all());
    });
    group.bench_function("unchanged_rescan_side_by_side", |bencher| {
        bencher
            .to_async(&runtime)
            .iter(|| bench.scan(Order::SideBySide));
    });
    group.finish();
}

criterion_group!(benches, scan_benchmarks);
criterion_main!(benches);

fn local_providers() -> Vec<std::sync::Arc<dyn foxden_library::build::LocalMetadataProvider>> {
    vec![std::sync::Arc::new(foxden_library::build::NfoProvider)]
}
