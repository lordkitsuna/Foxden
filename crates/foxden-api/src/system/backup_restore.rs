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
use foxden_model::generated::objects::EncodingOptions;
use uuid::Uuid;
use zip::ZipArchive;

use crate::config::config_defaults;
use crate::config::config_store::ConfigStore;
use crate::config::named_configuration::NamedConfiguration;
use crate::config::transcode_folder;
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
    // What the running server uses, before the archive's files replace it.
    let current_encoding = read_encoding(&paths.config_dir);
    let archive = path.to_path_buf();
    let extracted = tokio::task::spawn_blocking(move || -> Result<(), BackupError> {
        let limit = ExpansionLimit::for_archive(fs::metadata(&archive)?.len());
        targets.extract(&archive, limit)
    })
    .await
    .map_err(io::Error::other)?;
    let result = match extracted {
        Ok(()) if manifest.options.database => import_tables(database, &staging).await,
        Ok(()) => Ok(()),
        Err(error) => Err(error),
    };
    let _ = fs::remove_dir_all(&staging);
    // Even after a failed restore: some files may be back.
    check_restored_encoding(paths, database, current_encoding.as_ref()).await;
    result
}

/// The `encoding` configuration in `config_dir`, if it can be read.
fn read_encoding(config_dir: &Path) -> Option<EncodingOptions> {
    let read = ConfigStore::open(config_dir).and_then(|store| store.encoding());
    match read {
        Ok(options) => Some(options),
        Err(error) => {
            tracing::warn!(%error, "cannot read the encoding configuration");
            None
        }
    }
}

/// The restored `encoding.toml` held to what a dashboard save allows
/// (audit 2026-12-25): `EncoderAppPath` cannot change (it keeps the
/// value from before the restore, else the default), and
/// `TranscodingTempPath` must be an existing folder that
/// `transcode_folder::problems` takes (else it goes back to the
/// default). Each reset is logged.
async fn check_restored_encoding(
    paths: &ServerPaths,
    database: &Database,
    current: Option<&EncodingOptions>,
) {
    let Ok(store) = ConfigStore::open(&paths.config_dir) else {
        tracing::error!("cannot read the restored configuration to check it");
        return;
    };
    let defaults = config_defaults::encoding_options();
    // Over Jellyfin's defaults, as a dashboard save writes it: the whole
    // file is saved back below, and keys a hand-edited (or missing) file
    // lacks would otherwise be written as the DTO's zeros, which ffmpeg
    // jobs then read as set (`DownMixAudioBoost = 0` mutes a downmix).
    let mut restored: EncodingOptions =
        match store.named(NamedConfiguration::Encoding.key(), &defaults) {
            Ok(restored) => restored,
            Err(error) => {
                tracing::error!(%error, "cannot read the restored encoding configuration");
                return;
            }
        };
    let kept = current.unwrap_or(&defaults);
    let mut changed = false;
    if restored.encoder_app_path != kept.encoder_app_path {
        tracing::warn!(
            restored = ?restored.encoder_app_path,
            kept = ?kept.encoder_app_path,
            "the backup's EncoderAppPath is not restored: the dashboard cannot change it either"
        );
        restored.encoder_app_path.clone_from(&kept.encoder_app_path);
        restored
            .encoder_app_path_display
            .clone_from(&kept.encoder_app_path_display);
        changed = true;
    }
    let folder: Option<String> = restored
        .transcoding_temp_path
        .as_deref()
        .map(str::trim)
        .filter(|folder| !folder.is_empty())
        .map(str::to_owned);
    if let Some(folder) = folder {
        let problems = transcode_folder_problems(Path::new(&folder), paths, database).await;
        if !problems.is_empty() {
            tracing::warn!(
                folder = %folder,
                problems = %problems.join(" "),
                "the backup's TranscodingTempPath is not restored; the default is used"
            );
            restored
                .transcoding_temp_path
                .clone_from(&defaults.transcoding_temp_path);
            changed = true;
        }
    }
    if !changed {
        return;
    }
    if let Err(error) = store.save_named(NamedConfiguration::Encoding.key(), &restored) {
        tracing::error!(%error, "cannot save the checked encoding configuration");
    }
}

/// Why `folder` cannot be the transcode folder here: what a dashboard
/// save checks (it must exist, and `transcode_folder::problems` against
/// the restored libraries).
async fn transcode_folder_problems(
    folder: &Path,
    paths: &ServerPaths,
    database: &Database,
) -> Vec<String> {
    if !folder.is_dir() {
        return vec!["The folder does not exist.".to_owned()];
    }
    let libraries = match database.libraries().all().await {
        Ok(libraries) => libraries,
        Err(error) => return vec![format!("The libraries cannot be read: {error}")],
    };
    let mut locations = Vec::new();
    for library in &libraries {
        locations.extend(library.locations());
    }
    transcode_folder::problems(folder, &locations, paths)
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

/// The most bytes one archive entry may expand to.
const MAX_ENTRY_BYTES: u64 = 16 * 1024 * 1024 * 1024;

/// How many times its own size an archive may expand to in all. Deflate
/// reaches about 1000 (a zip bomb); a backup's table text and images come
/// to far less.
const MAX_EXPANSION: u64 = 100;

/// What any archive may expand to in all, however small it is.
const MIN_TOTAL_BYTES: u64 = 1024 * 1024 * 1024;

/// How far an archive may expand when it is restored (audit 2026-12-25):
/// the restore runs unattended at start, where a zip bomb would fill the
/// disk. The sizes the archive declares are checked before anything is
/// written, the bytes really written while extracting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ExpansionLimit {
    entry_bytes: u64,
    total_bytes: u64,
}

impl ExpansionLimit {
    /// The limit for an archive of `archive_bytes`.
    fn for_archive(archive_bytes: u64) -> Self {
        Self {
            entry_bytes: MAX_ENTRY_BYTES,
            total_bytes: archive_bytes
                .saturating_mul(MAX_EXPANSION)
                .max(MIN_TOTAL_BYTES),
        }
    }

    /// The refusal for an archive past this limit.
    fn refusal(self) -> BackupError {
        BackupError::Refused(format!(
            "The archive expands to more than its limits ({} bytes for one entry, {} in all) and is not restored.",
            self.entry_bytes, self.total_bytes
        ))
    }
}

impl Targets {
    /// Writes each entry to its folder, overwriting; entries outside the
    /// five folders, or with unsafe names, are skipped. Trickplay sets go
    /// to the trickplay folder in use (ADR 0071), also those an older
    /// backup holds under `Data/trickplay`. An archive past `limit` is
    /// refused: before anything is written when its declared sizes are,
    /// else when the bytes written reach it.
    fn extract(&self, archive: &Path, limit: ExpansionLimit) -> Result<(), BackupError> {
        let mut zip = ZipArchive::new(BufReader::new(File::open(archive)?))?;
        let mut declared: u64 = 0;
        for index in 0..zip.len() {
            let entry = zip.by_index_data(index)?;
            if entry.is_dir() {
                continue;
            }
            declared = declared.saturating_add(entry.size());
            if entry.size() > limit.entry_bytes || declared > limit.total_bytes {
                return Err(limit.refusal());
            }
        }
        let mut written: u64 = 0;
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
            // One byte past what may still be written tells an entry
            // larger than it declared.
            let allowed = limit
                .entry_bytes
                .min(limit.total_bytes.saturating_sub(written));
            let mut bounded = io::Read::take(&mut entry, allowed.saturating_add(1));
            let copied = io::copy(&mut bounded, &mut file)?;
            if copied > allowed {
                drop(file);
                let _ = fs::remove_file(&target);
                return Err(limit.refusal());
            }
            written += copied;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::path::Path;
    use std::path::PathBuf;

    use zip::ZipWriter;
    use zip::write::SimpleFileOptions;

    use super::ExpansionLimit;
    use super::Targets;

    /// A deflated archive at `path` with `entries` (name, bytes).
    fn archive(path: &Path, entries: &[(&str, Vec<u8>)]) {
        let mut zip = ZipWriter::new(std::fs::File::create(path).expect("creates"));
        for (name, bytes) in entries {
            zip.start_file(*name, SimpleFileOptions::default())
                .expect("entry");
            zip.write_all(bytes).expect("writes");
        }
        zip.finish().expect("finishes");
    }

    fn targets(root: &Path) -> Targets {
        let folder = |name: &str| -> PathBuf { root.join(name) };
        Targets {
            staging: folder("staging"),
            config: folder("config"),
            data: folder("data"),
            metadata: folder("metadata"),
            trickplay: folder("trickplay"),
        }
    }

    #[test]
    fn archives_past_the_limits_are_refused() {
        let dir = tempfile::tempdir().expect("a folder");
        let path = dir.path().join("backup.zip");
        archive(
            &path,
            &[
                ("Config/small.toml", vec![b'a'; 10]),
                ("Config/large.toml", vec![b'a'; 1000]),
            ],
        );
        let targets = targets(dir.path());
        let per_entry = ExpansionLimit {
            entry_bytes: 100,
            total_bytes: 10_000,
        };
        let refused = targets.extract(&path, per_entry);
        assert!(refused.is_err(), "one entry is too large");
        assert!(
            !dir.path().join("config").exists(),
            "refused before anything was written"
        );
        let in_all = ExpansionLimit {
            entry_bytes: 10_000,
            total_bytes: 500,
        };
        assert!(targets.extract(&path, in_all).is_err(), "too large in all");
        let enough = ExpansionLimit {
            entry_bytes: 1000,
            total_bytes: 1010,
        };
        targets.extract(&path, enough).expect("fits exactly");
        assert_eq!(
            std::fs::read(dir.path().join("config/large.toml"))
                .expect("restored")
                .len(),
            1000
        );
    }

    #[test]
    fn the_limit_grows_with_the_archive() {
        let small = ExpansionLimit::for_archive(1);
        assert_eq!(small.total_bytes, super::MIN_TOTAL_BYTES);
        let large = ExpansionLimit::for_archive(100 * 1024 * 1024 * 1024);
        assert_eq!(
            large.total_bytes,
            100 * 1024 * 1024 * 1024 * super::MAX_EXPANSION
        );
        assert_eq!(large.entry_bytes, super::MAX_ENTRY_BYTES);
    }
}
