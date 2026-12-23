//! `ServerPaths`: where the server keeps its data, config, cache and logs.

use std::fs;
use std::io;
use std::path::Path;
use std::path::PathBuf;

use crate::ItemId;
use crate::TrickplayStore;

/// The server's directories (Jellyfin's `--datadir`, `--configdir`,
/// `--cachedir`, `--logdir`, `--webdir`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerPaths {
    /// Program data (metadata, transcodes, plugins).
    pub data_dir: PathBuf,
    /// Configuration files (`system.toml`, `network.toml`, ...).
    pub config_dir: PathBuf,
    /// Caches (images, transcode temp files).
    pub cache_dir: PathBuf,
    /// Log files.
    pub log_dir: PathBuf,
    /// The web client files, served under `/web/`.
    pub web_dir: PathBuf,
    /// Trickplay sets (ADR 0071): `<internal data>/trickplay` unless the
    /// server is started with `TrickplayPath` set ([`Self::with_trickplay`]).
    pub trickplay: TrickplayStore,
}

impl ServerPaths {
    /// Paths with Jellyfin's layout below `data_dir`: `config/`, `cache/`
    /// and `log/` unless given.
    #[must_use]
    pub fn new(
        data_dir: &Path,
        config_dir: Option<&Path>,
        cache_dir: Option<&Path>,
        log_dir: Option<&Path>,
        web_dir: &Path,
    ) -> Self {
        let below = |given: Option<&Path>, name: &str| {
            given.map_or_else(|| data_dir.join(name), Path::to_path_buf)
        };
        Self {
            data_dir: data_dir.to_path_buf(),
            config_dir: below(config_dir, "config"),
            cache_dir: below(cache_dir, "cache"),
            log_dir: below(log_dir, "log"),
            web_dir: web_dir.to_path_buf(),
            trickplay: TrickplayStore::in_folder(&TrickplayStore::default_root(
                &Self::internal_data_dir_of(data_dir),
            )),
        }
    }

    /// These paths with trickplay sets kept in `trickplay`.
    #[must_use]
    pub fn with_trickplay(mut self, trickplay: TrickplayStore) -> Self {
        self.trickplay = trickplay;
        self
    }

    /// Jellyfin's `DataPath`: `<data_dir>/data` (holds `device.txt`).
    #[must_use]
    pub fn internal_data_dir(&self) -> PathBuf {
        Self::internal_data_dir_of(&self.data_dir)
    }

    /// Jellyfin's `DataPath` below the program data folder `data_dir`.
    #[must_use]
    pub fn internal_data_dir_of(data_dir: &Path) -> PathBuf {
        data_dir.join("data")
    }

    /// Jellyfin's default `InternalMetadataPath`: `<data_dir>/metadata`.
    #[must_use]
    pub fn metadata_dir(&self) -> PathBuf {
        Self::metadata_dir_of(&self.data_dir)
    }

    /// Jellyfin's default `InternalMetadataPath` below the program data
    /// folder `data_dir`.
    #[must_use]
    pub fn metadata_dir_of(data_dir: &Path) -> PathBuf {
        data_dir.join("metadata")
    }

    /// An item's own metadata folder below `metadata_dir`,
    /// `<metadata>/library/<id[..2]>/<id>` (ids in Jellyfin's `N` format;
    /// `BaseItem.GetInternalMetadataPath`): its chapter pictures, uploaded
    /// images and subtitles.
    #[must_use]
    pub fn item_metadata_dir(metadata_dir: &Path, id: ItemId) -> PathBuf {
        let hex = id.as_uuid().simple().to_string();
        metadata_dir.join("library").join(&hex[..2]).join(hex)
    }

    /// An item's chapter pictures folder below `metadata_dir`
    /// (`PathManager.GetChapterImageFolderPath`).
    #[must_use]
    pub fn chapter_images_dir(metadata_dir: &Path, id: ItemId) -> PathBuf {
        Self::item_metadata_dir(metadata_dir, id).join("chapters")
    }

    /// Jellyfin's default transcode folder: `<cache_dir>/transcodes`.
    #[must_use]
    pub fn transcode_dir(&self) -> PathBuf {
        self.cache_dir.join("transcodes")
    }

    /// Creates the data, config, cache and log directories if missing (the
    /// web directory is read-only input), readable by the server's user
    /// and group only: they hold the users' data, logs and backups.
    /// Existing directories keep their permissions.
    ///
    /// # Errors
    /// A directory cannot be created.
    pub fn create_dirs(&self) -> io::Result<()> {
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o750);
        }
        for dir in [
            &self.data_dir,
            &self.config_dir,
            &self.cache_dir,
            &self.log_dir,
        ] {
            builder.create(dir)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn new_directories_are_not_world_readable() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().expect("folder");
        let data = root.path().join("data");
        let paths = ServerPaths::new(&data, None, None, None, root.path());
        paths.create_dirs().expect("created");
        let mode = fs::metadata(&data).expect("there").permissions().mode();
        assert_eq!(mode & 0o007, 0, "{mode:o}");
    }

    #[test]
    fn defaults_live_below_the_data_dir() {
        let paths = ServerPaths::new(
            Path::new("/srv/jf"),
            None,
            Some(Path::new("/tmp/c")),
            None,
            Path::new("/w"),
        );
        assert_eq!(paths.config_dir, Path::new("/srv/jf/config"));
        assert_eq!(paths.cache_dir, Path::new("/tmp/c"));
        assert_eq!(paths.log_dir, Path::new("/srv/jf/log"));
    }
}
