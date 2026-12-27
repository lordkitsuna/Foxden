//! `BackupArchive`: the server's backups (ADR 0029): zip files in
//! `<data>/backups` with Jellyfin's manifest, the tables as PostgreSQL
//! `COPY` text, the configuration and the data folders.

use std::collections::HashSet;
use std::fs;
use std::fs::File;
use std::io;
use std::io::BufReader;
use std::io::Read;
use std::path::Path;
use std::path::PathBuf;

use chrono::DateTime;
use chrono::Local;
use chrono::Utc;
use foxden_core::ServerPaths;
use foxden_db::Database;
use foxden_model::generated::objects::BackupManifestDto;
use foxden_model::generated::objects::BackupOptionsDto;
use serde::Deserialize;
use serde::Serialize;
use tokio::io::AsyncWriteExt;
use uuid::Uuid;
use zip::CompressionMethod;
use zip::ZipArchive;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

/// Our backup format's version (Jellyfin's is `0.2.0`).
pub const BACKUP_ENGINE_VERSION: &str = "rs-1";
/// The manifest's name in the archive.
const MANIFEST_ENTRY: &str = "manifest.json";
/// Jellyfin refuses to start a backup with less free space.
const REQUIRED_FREE_BYTES: u64 = 5_368_709_115;

/// `manifest.json`: Jellyfin's `BackupManifest` plus the migrations.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct BackupManifest {
    pub server_version: String,
    pub backup_engine_version: String,
    pub date_created: DateTime<Utc>,
    pub database_tables: Vec<String>,
    pub options: BackupOptions,
    /// The applied migration versions (ours).
    #[serde(default)]
    pub migrations: Vec<i64>,
}

/// What a backup holds besides the configuration.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
#[expect(clippy::struct_excessive_bools, reason = "Jellyfin's BackupOptions")]
pub struct BackupOptions {
    pub metadata: bool,
    pub trickplay: bool,
    pub subtitles: bool,
    pub database: bool,
}

impl BackupOptions {
    #[must_use]
    pub const fn from_dto(dto: &BackupOptionsDto) -> Self {
        Self {
            metadata: dto.metadata,
            trickplay: dto.trickplay,
            subtitles: dto.subtitles,
            database: dto.database,
        }
    }

    #[must_use]
    pub const fn to_dto(self) -> BackupOptionsDto {
        BackupOptionsDto {
            metadata: self.metadata,
            trickplay: self.trickplay,
            subtitles: self.subtitles,
            database: self.database,
        }
    }
}

impl BackupManifest {
    /// The API's view of this manifest, found at `path`.
    #[must_use]
    pub fn to_dto(&self, path: &Path) -> BackupManifestDto {
        BackupManifestDto {
            backup_engine_version: self.backup_engine_version.clone(),
            date_created: self.date_created.into(),
            options: self.options.to_dto(),
            path: path.display().to_string(),
            server_version: self.server_version.clone(),
        }
    }
}

/// Why a backup could not be made or read.
#[derive(Debug, thiserror::Error)]
pub enum BackupError {
    #[error(
        "The backup directory '{0}' does not have at least '5 GB' free space. Cannot create backup."
    )]
    NotEnoughSpace(String),
    #[error(transparent)]
    Database(#[from] foxden_db::Error),
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Zip(#[from] zip::result::ZipError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    /// The archive cannot be restored into this server.
    #[error("{0}")]
    Refused(String),
}

/// What a new backup is made from.
#[derive(Debug, Clone, Copy)]
pub struct NewBackup<'a> {
    pub database: &'a Database,
    pub paths: &'a ServerPaths,
    pub server_version: &'a str,
    pub options: BackupOptions,
}

/// The backups of a server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupArchive {
    folder: PathBuf,
}

impl BackupArchive {
    /// `<data>/backups` (Jellyfin's `BackupPath`).
    #[must_use]
    pub fn of(paths: &ServerPaths) -> Self {
        Self {
            folder: paths.internal_data_dir().join("backups"),
        }
    }

    /// The backup folder.
    #[must_use]
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// `path` reduced to its file name inside the backup folder
    /// (`SanitizePath`).
    #[must_use]
    pub fn path_of(&self, path: &str) -> PathBuf {
        let name = Path::new(path).file_name().unwrap_or_default();
        self.folder.join(name)
    }

    /// Every `*.zip` in the folder with a readable manifest.
    #[must_use]
    pub fn list(&self) -> Vec<(PathBuf, BackupManifest)> {
        let Ok(entries) = fs::read_dir(&self.folder) else {
            return Vec::new();
        };
        let mut backups = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|extension| extension != "zip") || !path.is_file() {
                continue;
            }
            match read_manifest(&path) {
                Ok(Some(manifest)) => backups.push((path, manifest)),
                Ok(None) => {}
                Err(error) => {
                    tracing::warn!(path = %path.display(), %error, "Tried to load manifest from archive but failed");
                }
            }
        }
        backups
    }

    /// Writes a new backup (`CreateBackupAsync`); a failed one is removed.
    ///
    /// # Errors
    /// Too little space, or the database or a file cannot be read or
    /// written.
    pub async fn create(
        &self,
        request: NewBackup<'_>,
    ) -> Result<(PathBuf, BackupManifest), BackupError> {
        private_folder(&self.folder)?;
        let free = crate::folder_storage(&self.folder).free_space;
        if u64::try_from(free).unwrap_or(0) < REQUIRED_FREE_BYTES {
            return Err(BackupError::NotEnoughSpace(
                self.folder.display().to_string(),
            ));
        }
        let created = Utc::now();
        let name = format!(
            "jellyfin-backup-{}.zip",
            created.with_timezone(&Local).format("%Y%m%d%H%M%S")
        );
        let path = self.folder.join(name);
        tracing::info!(path = %path.display(), "Attempting to create a new backup");
        let staging = self
            .folder
            .join(format!(".staging-{}", Uuid::new_v4().simple()));
        private_folder(&staging)?;
        let result = write(request, &staging, &path, created).await;
        let _ = fs::remove_dir_all(&staging);
        match result {
            Ok(manifest) => {
                tracing::info!("Backup created");
                Ok((path, manifest))
            }
            Err(error) => {
                tracing::error!(%error, path = %path.display(), "Failed to create backup, removing it");
                let _ = fs::remove_file(path.with_extension("zip.partial"));
                Err(error)
            }
        }
    }
}

/// Creates `folder` (and its parents) for the server's user alone, if
/// missing: backups hold the database, password hashes included.
fn private_folder(folder: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(folder)
}

/// Creates (or empties) `path`, readable by the server's user alone.
fn private_file(path: &Path) -> io::Result<File> {
    let mut options = File::options();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

/// The tables staged, then the zip written beside `path` and renamed.
async fn write(
    request: NewBackup<'_>,
    staging: &Path,
    path: &Path,
    created: DateTime<Utc>,
) -> Result<BackupManifest, BackupError> {
    let (database_tables, migrations) =
        export_tables(request.database, staging, request.options).await?;
    let manifest = BackupManifest {
        server_version: request.server_version.to_owned(),
        backup_engine_version: BACKUP_ENGINE_VERSION.to_owned(),
        date_created: created,
        database_tables,
        options: request.options,
        migrations,
    };
    let sources = Sources::new(request.paths, staging, request.options);
    let partial = path.with_extension("zip.partial");
    let manifest_json = serde_json::to_vec(&manifest)?;
    tokio::task::spawn_blocking(move || sources.write_zip(&partial, &manifest_json))
        .await
        .map_err(io::Error::other)??;
    fs::rename(path.with_extension("zip.partial"), path)?;
    Ok(manifest)
}

/// Writes each table to `<staging>/<table>.copy` (none unless the options
/// ask for the database); returns the tables and the migrations.
async fn export_tables(
    database: &Database,
    staging: &Path,
    options: BackupOptions,
) -> Result<(Vec<String>, Vec<i64>), BackupError> {
    let mut export = database.begin_export().await?;
    let migrations = export.migrations().await?;
    let mut tables = Vec::new();
    if options.database {
        tracing::info!("Begin Database backup");
        tables = export.tables().await?;
        for table in &tables {
            let file = tokio::fs::File::create(staging.join(format!("{table}.copy"))).await?;
            let mut writer = tokio::io::BufWriter::new(file);
            let bytes = export.copy_out(table, &mut writer).await?;
            writer.flush().await?;
            tracing::info!(table, bytes, "Backup of table {table} created");
        }
    }
    export.finish().await?;
    Ok((tables, migrations))
}

/// The folders a backup copies, with their names in the archive.
struct Sources {
    folders: Vec<(PathBuf, &'static str, Vec<PathBuf>)>,
}

impl Sources {
    fn new(paths: &ServerPaths, staging: &Path, options: BackupOptions) -> Self {
        let data = paths.internal_data_dir();
        let mut skipped_data = vec![data.join("backups")];
        if !options.subtitles {
            skipped_data.push(data.join("subtitles"));
        }
        // Trickplay sets go under `Trickplay` when asked for, wherever
        // they are kept (ADR 0071), never under `Data`.
        let trickplay = &paths.trickplay;
        skipped_data.push(trickplay.root().to_path_buf());
        skipped_data.extend(trickplay.previous().map(Path::to_path_buf));
        let mut folders = vec![
            (staging.to_path_buf(), "Database", Vec::new()),
            (paths.config_dir.clone(), "Config", Vec::new()),
            (data, "Data", skipped_data),
        ];
        if options.metadata {
            folders.push((paths.metadata_dir(), "Metadata", Vec::new()));
        }
        if options.trickplay {
            folders.push((trickplay.root().to_path_buf(), "Trickplay", Vec::new()));
            if let Some(previous) = trickplay.previous() {
                folders.push((previous.to_path_buf(), "Trickplay", Vec::new()));
            }
        }
        Self { folders }
    }

    /// The zip at `path`: every file of the folders, then the manifest.
    /// A name comes once, from the first folder that has it: a trickplay
    /// set still moving (ADR 0071) can be in the folder in use and the
    /// previous one, and a second entry of a name fails the whole zip.
    fn write_zip(&self, path: &Path, manifest: &[u8]) -> Result<(), BackupError> {
        let mut zip = ZipWriter::new(private_file(path)?);
        let mut names: HashSet<String> = HashSet::new();
        for (folder, prefix, skipped) in &self.folders {
            let mut files = Vec::new();
            collect_files(folder, skipped, &mut files);
            files.sort();
            for file in files {
                let Ok(relative) = file.strip_prefix(folder) else {
                    continue;
                };
                let name = format!("{prefix}/{}", relative.to_string_lossy());
                if !names.insert(name.clone()) {
                    continue;
                }
                let size = fs::metadata(&file)?.len();
                zip.start_file(name, entry_options(size))?;
                io::copy(&mut BufReader::new(File::open(&file)?), &mut zip)?;
            }
        }
        zip.start_file(MANIFEST_ENTRY, entry_options(0))?;
        io::Write::write_all(&mut zip, manifest)?;
        zip.finish()?.sync_all()?;
        Ok(())
    }
}

fn entry_options(size: u64) -> SimpleFileOptions {
    SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .large_file(size >= u64::from(u32::MAX))
}

/// The regular files below `folder`, outside the `skipped` folders and
/// without unfinished writes (`*.tmp`, `*.partial`).
fn collect_files(folder: &Path, skipped: &[PathBuf], files: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if skipped.contains(&path) {
            continue;
        }
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => collect_files(&path, skipped, files),
            Ok(kind) if kind.is_file() => {
                let unfinished = path
                    .extension()
                    .is_some_and(|extension| extension == "tmp" || extension == "partial");
                if !unfinished {
                    files.push(path);
                }
            }
            _ => {}
        }
    }
}

/// The manifest of the archive at `path`; `None` when it has none.
///
/// # Errors
/// The file is not a readable zip or the manifest is not ours or
/// Jellyfin's shape.
pub fn read_manifest(path: &Path) -> Result<Option<BackupManifest>, BackupError> {
    let mut archive = ZipArchive::new(BufReader::new(File::open(path)?))?;
    let mut entry = match archive.by_name(MANIFEST_ENTRY) {
        Ok(entry) => entry,
        Err(zip::result::ZipError::FileNotFound) => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let mut text = Vec::new();
    entry.read_to_end(&mut text)?;
    Ok(Some(serde_json::from_slice(&text)?))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::fs::File;
    use std::io::Read;

    use zip::ZipArchive;

    use super::Sources;

    #[test]
    fn a_set_in_both_trickplay_folders_is_written_once() {
        let dir = tempfile::tempdir().expect("a folder");
        let current = dir.path().join("current");
        let previous = dir.path().join("previous");
        for (folder, text) in [(&current, "current"), (&previous, "previous")] {
            fs::create_dir_all(folder.join("4c/set")).expect("folders");
            fs::write(folder.join("4c/set/0.jpg"), text).expect("a tile");
        }
        fs::write(previous.join("4c/set/1.jpg"), "only here").expect("a tile");
        let sources = Sources {
            folders: vec![
                (current, "Trickplay", Vec::new()),
                (previous, "Trickplay", Vec::new()),
            ],
        };
        let path = dir.path().join("backup.zip");
        sources.write_zip(&path, b"{}").expect("the zip is written");
        let mut archive = ZipArchive::new(File::open(&path).expect("opens")).expect("a zip");
        let mut names: Vec<String> = archive
            .file_names()
            .map(|name| name.expect("a name").into_owned())
            .collect();
        names.sort();
        assert_eq!(
            names,
            [
                "Trickplay/4c/set/0.jpg",
                "Trickplay/4c/set/1.jpg",
                "manifest.json"
            ],
            "each name once"
        );
        let mut text = String::new();
        archive
            .by_name("Trickplay/4c/set/0.jpg")
            .expect("the entry")
            .read_to_string(&mut text)
            .expect("reads");
        assert_eq!(text, "current", "the folder in use wins");
    }
}
