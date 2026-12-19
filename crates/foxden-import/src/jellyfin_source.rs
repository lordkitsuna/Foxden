//! `JellyfinSource`: a Jellyfin 10.11 installation opened for import.
//!
//! The source is never written to: `jellyfin.db` (with its write-ahead
//! log, when Jellyfin left one) is copied into a temporary folder and
//! read there.

use std::env;
use std::fs;
use std::io;
use std::path::Path;
use std::path::PathBuf;

use foxden_library::metadata::XmlElement;
use rusqlite::Connection;
use tempfile::TempDir;

use crate::import_error::ImportError;
use crate::migration_history;
use crate::path_map;
use crate::path_map::PathMap;
use crate::path_map::PathMapping;
use crate::source_report::KindCount;
use crate::source_report::SourceReport;
use crate::source_report::TableCount;

/// The `Type` of Jellyfin's root folder, whose path is
/// `<program data>/root` as Jellyfin saw it.
const ROOT_FOLDER_TYPE: &str = "MediaBrowser.Controller.Entities.AggregateFolder";

/// The seeded row every 10.11 database has (`Type` `PLACEHOLDER`), which
/// holds detached user data; not an item.
pub const PLACEHOLDER_ID: &str = "00000000-0000-0000-0000-000000000001";

/// Tables counted in the report, in the order they are imported.
const COUNTED_TABLES: [&str; 18] = [
    "Users",
    "ApiKeys",
    "Devices",
    "DeviceOptions",
    "DisplayPreferences",
    "ItemDisplayPreferences",
    "CustomItemDisplayPreferences",
    "ActivityLogs",
    "BaseItems",
    "BaseItemImageInfos",
    "ItemValues",
    "Peoples",
    "MediaStreamInfos",
    "Chapters",
    "KeyframeData",
    "MediaSegments",
    "TrickplayInfos",
    "UserData",
];

/// Where the installation is, and what to make of its stored paths.
#[derive(Debug, Clone, Default)]
pub struct SourceOptions {
    /// Jellyfin's program data folder (`--datadir`; the container's
    /// `/config`, `/var/lib/jellyfin` for the packages).
    pub program_data: PathBuf,
    /// Jellyfin's configuration folder, when not `<program data>/config`
    /// (`/etc/jellyfin` for the packages).
    pub config_dir: Option<PathBuf>,
    /// Folders that moved (media roots, a separate metadata folder).
    pub mappings: Vec<PathMapping>,
}

/// The installation's folders on this host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceFolders {
    /// The program data folder.
    pub program_data: PathBuf,
    /// The configuration folder (the XML files).
    pub config: PathBuf,
    /// `<program data>/data` (`%AppDataPath%`).
    pub data: PathBuf,
    /// The metadata folder (`%MetadataPath%`).
    pub metadata: PathBuf,
}

impl SourceFolders {
    /// Whether `path` (a stored path, mapped) is a file of Jellyfin's
    /// own: below its program data, configuration or metadata folder,
    /// with no `.` or `..` part below it to climb out. Only those are
    /// copied into this server's folders; the database names them, and
    /// a crafted one could name any file the server can read.
    #[must_use]
    pub fn holds(&self, path: &Path) -> bool {
        use std::path::Component;

        [&self.program_data, &self.config, &self.metadata]
            .iter()
            .filter_map(|folder| path.strip_prefix(folder).ok())
            .any(|inside| {
                inside
                    .components()
                    .all(|part| matches!(part, Component::Normal(_)))
            })
    }
}

/// A Jellyfin 10.11 installation opened for import.
#[derive(Debug)]
pub struct JellyfinSource {
    folders: SourceFolders,
    /// The program data folder as Jellyfin saw it.
    stored_program_data: String,
    /// `MetadataPath` from `system.xml`, as Jellyfin saw it.
    stored_metadata: Option<String>,
    /// The `--map` rewrites for media folders.
    mappings: Vec<PathMapping>,
    paths: PathMap,
    connection: Connection,
    /// Holds the database copy `connection` reads.
    _snapshot: TempDir,
}

impl JellyfinSource {
    /// Opens the installation `options` describes.
    ///
    /// # Errors
    /// The folder holds no `jellyfin.db`, one Jellyfin 10.11 has not
    /// migrated or a newer Jellyfin has, or it cannot be read.
    pub fn open(options: &SourceOptions) -> Result<Self, ImportError> {
        let program_data = options.program_data.clone();
        let data = program_data.join("data");
        let database = data.join("jellyfin.db");
        if !database.is_file() {
            return Err(missing_database(&data));
        }
        let snapshot =
            tempfile::tempdir().map_err(|error| ImportError::io(env::temp_dir(), error))?;
        let copy = snapshot.path().join("jellyfin.db");
        copy_file(&database, &copy)?;
        let wal = data.join("jellyfin.db-wal");
        if wal.is_file() {
            copy_file(&wal, &snapshot.path().join("jellyfin.db-wal"))?;
        }
        let connection =
            Connection::open(&copy).map_err(|error| ImportError::database("opening", error))?;
        migration_history::check(&connection)?;
        let stored_program_data = stored_program_data(&connection)?;

        let config = options
            .config_dir
            .clone()
            .unwrap_or_else(|| program_data.join("config"));
        let mut paths = PathMap::new();
        paths.add(&stored_program_data, &program_data);
        for mapping in &options.mappings {
            paths.add(&mapping.from, &mapping.to);
        }
        let stored_metadata = configured_metadata_path(&config)?;
        let metadata = match &stored_metadata {
            Some(stored) => paths.map(stored),
            None => program_data.join("metadata"),
        };
        paths.add_virtual(path_map::APP_DATA_PATH, &data);
        paths.add_virtual(path_map::METADATA_PATH, &metadata);
        Ok(Self {
            folders: SourceFolders {
                program_data,
                config,
                data,
                metadata,
            },
            stored_program_data,
            stored_metadata,
            mappings: options.mappings.clone(),
            paths,
            connection,
            _snapshot: snapshot,
        })
    }

    /// The installation's folders on this host.
    #[must_use]
    pub fn folders(&self) -> &SourceFolders {
        &self.folders
    }

    /// Rewrites the installation's stored paths for this host.
    #[must_use]
    pub fn paths(&self) -> &PathMap {
        &self.paths
    }

    /// Rewrites the installation's stored paths to this server's folders
    /// (`data_dir` is its program data folder): Jellyfin's program data,
    /// `data` and metadata folders become ours, media folders go through
    /// the `--map` rewrites. Item paths keep their ids this way, since ids
    /// hash paths relative to the program data folder.
    #[must_use]
    pub fn target_paths(&self, data_dir: &Path) -> PathMap {
        let metadata = data_dir.join("metadata");
        let mut paths = PathMap::new();
        paths.add(&self.stored_program_data, data_dir);
        for mapping in &self.mappings {
            paths.add(&mapping.from, &mapping.to);
        }
        if let Some(stored) = &self.stored_metadata {
            paths.add(stored, &metadata);
        }
        paths.add_virtual(path_map::APP_DATA_PATH, &data_dir.join("data"));
        paths.add_virtual(path_map::METADATA_PATH, &metadata);
        paths
    }

    /// The program data folder as Jellyfin saw it (`/config` in its
    /// container).
    #[must_use]
    pub fn stored_program_data(&self) -> &str {
        &self.stored_program_data
    }

    /// The database (a private copy).
    #[must_use]
    pub fn connection(&self) -> &Connection {
        &self.connection
    }

    /// What the installation holds.
    ///
    /// # Errors
    /// The database or `root/default` cannot be read.
    pub fn report(&self) -> Result<SourceReport, ImportError> {
        let mut tables = Vec::new();
        for table in COUNTED_TABLES {
            let sql = if table == "BaseItems" {
                format!("SELECT COUNT(*) FROM BaseItems WHERE Id <> '{PLACEHOLDER_ID}'")
            } else {
                format!("SELECT COUNT(*) FROM \"{table}\"")
            };
            let rows = self
                .connection
                .query_row(&sql, [], |row| row.get::<_, i64>(0))
                .map_err(|error| ImportError::database(table, error))?;
            tables.push(TableCount {
                table: table.to_owned(),
                rows,
            });
        }
        Ok(SourceReport {
            stored_program_data: self.stored_program_data.clone(),
            folders: self.folders.clone(),
            tables,
            item_kinds: self.item_kinds()?,
            libraries: self.library_names()?,
        })
    }

    /// Items by their .NET type name.
    fn item_kinds(&self) -> Result<Vec<KindCount>, ImportError> {
        let context = "counting items by type";
        let mut statement = self
            .connection
            .prepare(&format!(
                "SELECT Type, COUNT(*) FROM BaseItems WHERE Id <> '{PLACEHOLDER_ID}' \
                 GROUP BY Type ORDER BY Type"
            ))
            .map_err(|error| ImportError::database(context, error))?;
        let rows = statement
            .query_map([], |row| {
                Ok(KindCount {
                    type_name: row.get(0)?,
                    items: row.get(1)?,
                })
            })
            .map_err(|error| ImportError::database(context, error))?;
        let mut kinds = Vec::new();
        for row in rows {
            kinds.push(row.map_err(|error| ImportError::database(context, error))?);
        }
        Ok(kinds)
    }

    /// The library folders in `root/default`, sorted.
    fn library_names(&self) -> Result<Vec<String>, ImportError> {
        let folder = self.folders.program_data.join("root").join("default");
        let entries = match fs::read_dir(&folder) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(ImportError::io(folder, error)),
        };
        let mut names = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|error| ImportError::io(&folder, error))?;
            if entry.path().is_dir() {
                names.push(entry.file_name().to_string_lossy().into_owned());
            }
        }
        names.sort();
        Ok(names)
    }
}

/// Why `data` holds no database Jellyfin 10.11 wrote.
fn missing_database(data: &Path) -> ImportError {
    if data.join("library.db").is_file() {
        ImportError::Unsupported(format!(
            "{} holds a Jellyfin database from before 10.11; start Jellyfin 10.11 \
             on it once so that it migrates, then import",
            data.display()
        ))
    } else {
        ImportError::Unsupported(format!(
            "{} holds no jellyfin.db: not a Jellyfin program data folder",
            data.display()
        ))
    }
}

/// The program data folder as Jellyfin saw it: the root folder's path
/// without its last part.
fn stored_program_data(connection: &Connection) -> Result<String, ImportError> {
    let context = "finding the root folder";
    let path: Option<String> = connection
        .query_row(
            "SELECT Path FROM BaseItems WHERE Type = ?1 LIMIT 1",
            [ROOT_FOLDER_TYPE],
            |row| row.get(0),
        )
        .map_err(|error| ImportError::database(context, error))?;
    let path = path.ok_or_else(|| {
        ImportError::Unsupported("the database's root folder has no path".to_owned())
    })?;
    match path.rfind(['/', '\\']) {
        Some(end) if path[end + 1..].eq_ignore_ascii_case("root") => Ok(path[..end].to_owned()),
        _ => Err(ImportError::Unsupported(format!(
            "the database's root folder is {path:?}, not <program data>/root"
        ))),
    }
}

/// `system.xml`'s `MetadataPath`, when set.
fn configured_metadata_path(config: &Path) -> Result<Option<String>, ImportError> {
    let path = config.join("system.xml");
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(ImportError::io(path, error)),
    };
    let roots = foxden_library::metadata::parse_roots(&text);
    let configured = roots
        .first()
        .and_then(|root| {
            root.elements()
                .find(|element| element.name == "MetadataPath")
        })
        .map(XmlElement::trimmed_text)
        .filter(|value| !value.is_empty());
    Ok(configured)
}

fn copy_file(from: &Path, to: &Path) -> Result<(), ImportError> {
    fs::copy(from, to)
        .map(|_| ())
        .map_err(|error| ImportError::io(from, error))
}
