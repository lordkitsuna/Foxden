//! Restoring a backup (ADR 0029): `POST /Backup/Restore` records the
//! archive and restarts the server; the next start restores it before
//! anything else runs (Jellyfin's `RestoreBackupAsync`).

use std::fs;
use std::fs::File;
use std::io;
use std::io::BufReader;
use std::path::Path;
use std::path::PathBuf;

use foxden_core::ServerPaths;
use foxden_db::Database;
use uuid::Uuid;
use zip::ZipArchive;

use crate::system::backup_archive;
use crate::system::backup_archive::BACKUP_ENGINE_VERSION;
use crate::system::backup_archive::BackupArchive;
use crate::system::backup_archive::BackupError;
use crate::system::backup_archive::BackupManifest;

/// The file in the backup folder naming the archive to restore at start.
const PENDING_FILE: &str = ".restore-pending";

/// Why an archive cannot be restored here.
#[derive(Debug, thiserror::Error)]
pub enum RestoreRefusal {
    #[error(
        "The loaded archive does not appear to be a backup as it is missing the 'manifest.json'."
    )]
    NotABackup,
    #[error(
        "The archive was made by another backup engine ({0}); only {BACKUP_ENGINE_VERSION} archives restore here."
    )]
    OtherEngine(String),
    #[error(
        "The archive was made with a different database schema; only backups of this schema version restore."
    )]
    OtherSchema,
}

/// Checks that `path` can be restored into `database`.
///
/// # Errors
/// The archive cannot be read (`Err`), or it cannot be restored here
/// (`Ok(Err(refusal))`).
pub async fn check(
    path: &Path,
    database: &Database,
) -> Result<Result<BackupManifest, RestoreRefusal>, BackupError> {
    let read_path = path.to_path_buf();
    let manifest = tokio::task::spawn_blocking(move || backup_archive::read_manifest(&read_path))
        .await
        .map_err(io::Error::other)??;
    let Some(manifest) = manifest else {
        return Ok(Err(RestoreRefusal::NotABackup));
    };
    if manifest.backup_engine_version != BACKUP_ENGINE_VERSION {
        return Ok(Err(RestoreRefusal::OtherEngine(
            manifest.backup_engine_version,
        )));
    }
    if manifest.migrations != database.applied_migrations().await? {
        return Ok(Err(RestoreRefusal::OtherSchema));
    }
    Ok(Ok(manifest))
}

impl BackupArchive {
    /// Records `archive` for the next start.
    ///
    /// # Errors
    /// The record cannot be written.
    pub fn schedule_restore(&self, archive: &Path) -> io::Result<()> {
        let name = archive.file_name().unwrap_or_default().to_string_lossy();
        fs::write(self.folder().join(PENDING_FILE), name.as_bytes())
    }

    /// The archive recorded for restoring, the record removed first (so a
    /// failing restore is not tried at every start).
    #[must_use]
    pub fn take_pending_restore(&self) -> Option<PathBuf> {
        let record = self.folder().join(PENDING_FILE);
        let name = fs::read_to_string(&record).ok()?;
        let _ = fs::remove_file(&record);
        Some(self.path_of(name.trim()))
    }
}

/// At start: restores the archive `POST /Backup/Restore` recorded, if any;
/// true when one was tried (the configuration is to be read again).
pub async fn restore_pending_backup(paths: &ServerPaths, database: &Database) -> bool {
    let Some(path) = BackupArchive::of(paths).take_pending_restore() else {
        return false;
    };
    tracing::warn!(archive = %path.display(), "Begin restoring system to {}", path.display());
    match restore(&path, paths, database).await {
        Ok(()) => tracing::warn!(archive = %path.display(), "Backup restored"),
        Err(error) => {
            tracing::error!(archive = %path.display(), %error, "Restoring the backup failed")
        }
    }
    true
}

/// Puts the archive's files back, then its tables (when it has them), in
/// one transaction.
///
/// # Errors
/// The archive cannot be restored here, or reading or writing fails.
pub async fn restore(
    path: &Path,
    paths: &ServerPaths,
    database: &Database,
) -> Result<(), BackupError> {
    let manifest = match check(path, database).await? {
        Ok(manifest) => manifest,
        Err(refusal) => return Err(BackupError::Refused(refusal.to_string())),
    };
    let staging = BackupArchive::of(paths)
        .folder()
        .join(format!(".restore-{}", Uuid::new_v4().simple()));
    let targets = Targets {
        staging: staging.clone(),
        config: paths.config_dir.clone(),
        data: paths.internal_data_dir(),
        metadata: paths.metadata_dir(),
        trickplay: paths.trickplay.root().to_path_buf(),
    };
    let archive = path.to_path_buf();
    let extracted = tokio::task::spawn_blocking(move || targets.extract(&archive))
        .await
        .map_err(io::Error::other)?;
    let result = match extracted {
        Ok(()) if manifest.options.database => import_tables(database, &staging).await,
        Ok(()) => Ok(()),
        Err(error) => Err(error),
    };
    let _ = fs::remove_dir_all(&staging);
    result
}

/// Every table emptied and refilled from `<staging>/<table>.copy`, parents
/// first; tables the archive lacks stay empty.
async fn import_tables(database: &Database, staging: &Path) -> Result<(), BackupError> {
    tracing::info!("Begin restoring Database");
    let mut import = database.begin_import().await?;
    for table in import.tables_in_order().await? {
        let file = staging.join(format!("{table}.copy"));
        let source = match tokio::fs::File::open(&file).await {
            Ok(source) => source,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                tracing::info!(
                    table,
                    "No backup of expected table {table} is present in backup, continuing anyway"
                );
                continue;
            }
            Err(error) => return Err(error.into()),
        };
        let rows = import
            .copy_in(&table, tokio::io::BufReader::new(source))
            .await?;
        tracing::info!(table, rows, "Restored table {table}");
    }
    import.commit().await?;
    Ok(())
}

/// Where each archive folder goes.
struct Targets {
    staging: PathBuf,
    config: PathBuf,
    data: PathBuf,
    metadata: PathBuf,
    trickplay: PathBuf,
}

impl Targets {
    /// Writes each entry to its folder, overwriting; entries outside the
    /// five folders, or with unsafe names, are skipped. Trickplay sets go
    /// to the trickplay folder in use (ADR 0071), also those an older
    /// backup holds under `Data/trickplay`.
    fn extract(&self, archive: &Path) -> Result<(), BackupError> {
        let mut zip = ZipArchive::new(BufReader::new(File::open(archive)?))?;
        for index in 0..zip.len() {
            let mut entry = zip.by_index(index)?;
            if entry.is_dir() {
                continue;
            }
            let Some(name) = entry.enclosed_name() else {
                tracing::warn!("skipping an archive entry with an unsafe name");
                continue;
            };
            let mut parts = name.components();
            let root = match parts.next().and_then(|part| part.as_os_str().to_str()) {
                Some("Database") => &self.staging,
                Some("Config") => &self.config,
                Some("Data") if parts.as_path().starts_with("trickplay") => {
                    parts.next();
                    &self.trickplay
                }
                Some("Data") => &self.data,
                Some("Metadata") => &self.metadata,
                Some("Trickplay") => &self.trickplay,
                _ => continue,
            };
            let target = root.join(parts.as_path());
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut file = File::create(&target)?;
            io::copy(&mut entry, &mut file)?;
        }
        Ok(())
    }
}
