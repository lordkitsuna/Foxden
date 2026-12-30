//! `ConfigStore`: the server, network and branding configuration, kept as
//! TOML files in the config directory (`system.toml`, `network.toml`,
//! `branding.toml`, replacing Jellyfin's `system.xml`, `network.xml` and
//! `branding.xml`), our extension switches (`extensions.toml`), our
//! transcoding settings (`transcoding.toml`) and storage settings
//! (`storage.toml`).
//!
//! A file holds the API's `ServerConfiguration`/`NetworkConfiguration`; keys
//! it lacks take Jellyfin's defaults, so a hand-edited file may list only
//! what it changes. Readers get cheap `Arc` snapshots; the locks only guard
//! an `Arc` swap, so a poisoned lock still holds a whole value and is used.

use std::fs;
use std::io;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::PoisonError;
use std::sync::RwLock;
use std::time::SystemTime;

use foxden_core::LocalNetwork;
use foxden_core::PathCase;
use foxden_model::generated::objects::EncodingOptions;
use foxden_model::generated::objects::NetworkConfiguration;
use foxden_model::generated::objects::ServerConfiguration;
use serde::Serialize;
use serde::de::DeserializeOwned;
use thiserror::Error;
use toml::Table;
use toml::Value;

use crate::BrandingOptions;
use crate::ExtensionOptions;
use crate::StorageOptions;
use crate::TranscodingOptions;
use crate::config::config_defaults;

const SERVER_FILE: &str = "system.toml";
const NETWORK_FILE: &str = "network.toml";
const BRANDING_FILE: &str = "branding.toml";
const EXTENSIONS_FILE: &str = "extensions.toml";
const TRANSCODING_FILE: &str = "transcoding.toml";
const STORAGE_FILE: &str = "storage.toml";
/// The `encoding` named configuration, written by `POST
/// /System/Configuration/encoding` (`save_named`). Its last reading is
/// kept until a save or the file's time or length changes (an edit by
/// hand is seen at the next use, as when it was read on each use).
const ENCODING_FILE: &str = "encoding.toml";

/// A configuration file could not be read or written.
#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("reading or writing {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("parsing {path}: {source}")]
    Parse {
        path: PathBuf,
        #[source]
        source: toml::de::Error,
    },
    #[error("serializing {path}: {source}")]
    Serialize {
        path: PathBuf,
        #[source]
        source: toml::ser::Error,
    },
}

/// The live server and network configuration.
#[derive(Debug)]
pub struct ConfigStore {
    config_dir: PathBuf,
    server: RwLock<Arc<ServerConfiguration>>,
    network: RwLock<Network>,
    branding: RwLock<Arc<BrandingOptions>>,
    extensions: Arc<ExtensionOptions>,
    transcoding: RwLock<Arc<TranscodingOptions>>,
    storage: RwLock<Arc<StorageOptions>>,
    /// `encoding.toml` as last read: every transcode, and each pacing
    /// tick of every job, reads it.
    encoding: Mutex<EncodingCache>,
}

/// The encoding file's last reading.
#[derive(Debug, Default)]
struct EncodingCache {
    /// Counts saves: a reading begun before one is not kept.
    saves: u64,
    file: Option<EncodingFile>,
}

/// `encoding.toml`'s keys as read, and the file's stamp then.
#[derive(Debug)]
struct EncodingFile {
    stamp: FileStamp,
    table: Table,
}

/// What tells that a file changed without reading it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    modified: SystemTime,
    length: u64,
}

impl FileStamp {
    /// `None` where the file system keeps no modification time.
    fn from_metadata(metadata: &fs::Metadata) -> Option<Self> {
        Some(Self {
            modified: metadata.modified().ok()?,
            length: metadata.len(),
        })
    }
}

/// The network configuration and the LAN it names, replaced together.
#[derive(Debug)]
struct Network {
    config: Arc<NetworkConfiguration>,
    local: Arc<LocalNetwork>,
}

impl Network {
    fn new(config: NetworkConfiguration) -> Self {
        let local = LocalNetwork::from_settings(
            &config.local_network_subnets,
            config.enable_i_pv4,
            config.enable_i_pv6,
        );
        Self {
            config: Arc::new(config),
            local: Arc::new(local),
        }
    }
}

impl ConfigStore {
    /// Loads both files from `config_dir`, writing defaults for a missing
    /// file.
    ///
    /// # Errors
    /// A file cannot be read, parsed or (when missing) written.
    pub fn open(config_dir: &Path) -> Result<Self, ConfigError> {
        let server = load(
            &config_dir.join(SERVER_FILE),
            &config_defaults::server_configuration(),
        )?;
        let mut network: NetworkConfiguration = load(
            &config_dir.join(NETWORK_FILE),
            &config_defaults::network_configuration(),
        )?;
        network.base_url = config_defaults::normalize_base_url(&network.base_url);
        let branding = load(&config_dir.join(BRANDING_FILE), &BrandingOptions::default())?;
        let extensions = load(
            &config_dir.join(EXTENSIONS_FILE),
            &ExtensionOptions::default(),
        )?;
        let transcoding = load(
            &config_dir.join(TRANSCODING_FILE),
            &TranscodingOptions::default(),
        )?;
        let storage = load(&config_dir.join(STORAGE_FILE), &StorageOptions::default())?;
        Ok(Self {
            config_dir: config_dir.to_path_buf(),
            server: RwLock::new(Arc::new(server)),
            network: RwLock::new(Network::new(network)),
            branding: RwLock::new(Arc::new(branding)),
            extensions: Arc::new(extensions),
            transcoding: RwLock::new(Arc::new(transcoding)),
            storage: RwLock::new(Arc::new(storage)),
            encoding: Mutex::default(),
        })
    }

    /// The `encoding` named configuration as `encoding.toml` holds it, or
    /// the DTO's defaults (no fallback font folder) without the file.
    ///
    /// # Errors
    /// The file cannot be read or parsed.
    pub fn encoding(&self) -> Result<EncodingOptions, ConfigError> {
        self.encoding_as()
    }

    /// `encoding.toml` read into `T` (a partial view whose missing keys
    /// stay `None`), or `T::default()` without the file.
    ///
    /// # Errors
    /// The file cannot be read or parsed.
    pub fn encoding_as<T: DeserializeOwned + Default>(&self) -> Result<T, ConfigError> {
        let path = self.config_dir.join(ENCODING_FILE);
        let Some(table) = self.encoding_table(&path)? else {
            return Ok(T::default());
        };
        Value::Table(table)
            .try_into::<T>()
            .map_err(|source| ConfigError::Parse { path, source })
    }

    /// `encoding.toml`'s keys (`None` without the file): the last reading
    /// while the file's stamp is the same, else read again.
    fn encoding_table(&self, path: &Path) -> Result<Option<Table>, ConfigError> {
        let io_error = |source| ConfigError::Io {
            path: path.to_path_buf(),
            source,
        };
        let saves = self.encoding_cache().saves;
        let stamp = match fs::metadata(path) {
            Ok(metadata) => FileStamp::from_metadata(&metadata),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(source) => return Err(io_error(source)),
        };
        if let Some(cached) = self.encoding_cache().file.as_ref()
            && stamp == Some(cached.stamp)
        {
            return Ok(Some(cached.table.clone()));
        }
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(source) => return Err(io_error(source)),
        };
        let table: Table = text.parse::<Table>().map_err(|source| ConfigError::Parse {
            path: path.to_path_buf(),
            source,
        })?;
        // A file replaced by hand since the stamp was taken has another
        // stamp at the next use; one saved meanwhile is read again.
        let mut cache = self.encoding_cache();
        if cache.saves == saves {
            cache.file = stamp.map(|stamp| EncodingFile {
                stamp,
                table: table.clone(),
            });
        }
        Ok(Some(table))
    }

    /// The encoding file's last reading. Its fields are only ever
    /// replaced whole, so a poisoned lock still holds a whole value.
    fn encoding_cache(&self) -> MutexGuard<'_, EncodingCache> {
        self.encoding.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// How item ids read paths (`EnableCaseSensitiveItemIds`).
    #[must_use]
    pub fn item_path_case(&self) -> PathCase {
        PathCase::from_sensitive(self.server().enable_case_sensitive_item_ids)
    }

    /// How by-name ids (people, genres, years, ...) read names.
    #[must_use]
    pub fn by_name_path_case(&self) -> PathCase {
        by_name_path_case(&self.server())
    }

    /// The current server configuration.
    #[must_use]
    pub fn server(&self) -> Arc<ServerConfiguration> {
        Arc::clone(&self.server.read().unwrap_or_else(PoisonError::into_inner))
    }

    /// The current network configuration.
    #[must_use]
    pub fn network(&self) -> Arc<NetworkConfiguration> {
        Arc::clone(
            &self
                .network
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .config,
        )
    }

    /// The LAN the current network configuration names, parsed once per
    /// change (it is asked on every authorized request).
    #[must_use]
    pub fn local_network(&self) -> Arc<LocalNetwork> {
        Arc::clone(
            &self
                .network
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .local,
        )
    }

    /// The current branding options.
    #[must_use]
    pub fn branding(&self) -> Arc<BrandingOptions> {
        Arc::clone(&self.branding.read().unwrap_or_else(PoisonError::into_inner))
    }

    /// The extension switches, read at start (no API changes them).
    #[must_use]
    pub fn extensions(&self) -> Arc<ExtensionOptions> {
        Arc::clone(&self.extensions)
    }

    /// Our transcoding settings (`transcoding.toml`).
    #[must_use]
    pub fn transcoding(&self) -> Arc<TranscodingOptions> {
        Arc::clone(
            &self
                .transcoding
                .read()
                .unwrap_or_else(PoisonError::into_inner),
        )
    }

    /// Our storage settings (`storage.toml`) as saved; the server uses
    /// them from its next start (`ServerPaths::trickplay` has the folder in
    /// use).
    #[must_use]
    pub fn storage(&self) -> Arc<StorageOptions> {
        Arc::clone(&self.storage.read().unwrap_or_else(PoisonError::into_inner))
    }

    /// The named configuration `key` kept in `<key>.toml` (Jellyfin's
    /// `<key>.xml`), over `defaults`; the defaults are written when the
    /// file is missing. For the keys without a live copy here (encoding,
    /// metadata, ...); `network` and `branding` have their own accessors.
    ///
    /// # Errors
    /// The file cannot be read, parsed or written.
    pub fn named<T: Serialize + DeserializeOwned>(
        &self,
        key: &str,
        defaults: &T,
    ) -> Result<T, ConfigError> {
        load(&self.config_dir.join(format!("{key}.toml")), defaults)
    }

    /// Saves the named configuration `key` (see `named`).
    ///
    /// # Errors
    /// The file cannot be written.
    pub fn save_named<T: Serialize>(&self, key: &str, value: &T) -> Result<(), ConfigError> {
        let path = self.config_dir.join(format!("{key}.toml"));
        let saved = save(&path, value);
        if path == self.config_dir.join(ENCODING_FILE) {
            // Within the file time's granularity a save can keep the
            // stamp (the same length).
            let mut cache = self.encoding_cache();
            cache.saves += 1;
            cache.file = None;
        }
        saved
    }

    /// Saves and applies new branding options.
    ///
    /// # Errors
    /// The file cannot be written; the live options are then unchanged.
    pub fn save_branding(&self, options: BrandingOptions) -> Result<(), ConfigError> {
        save(&self.config_dir.join(BRANDING_FILE), &options)?;
        *self
            .branding
            .write()
            .unwrap_or_else(PoisonError::into_inner) = Arc::new(options);
        Ok(())
    }

    /// Saves and applies a new server configuration.
    ///
    /// # Errors
    /// The file cannot be written; the live configuration is then unchanged.
    pub fn save_server(&self, config: ServerConfiguration) -> Result<(), ConfigError> {
        save(&self.config_dir.join(SERVER_FILE), &config)?;
        *self.server.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(config);
        Ok(())
    }

    /// Saves and applies new transcoding settings.
    ///
    /// # Errors
    /// The file cannot be written; the live settings are then unchanged.
    pub fn save_transcoding(&self, options: TranscodingOptions) -> Result<(), ConfigError> {
        save(&self.config_dir.join(TRANSCODING_FILE), &options)?;
        *self
            .transcoding
            .write()
            .unwrap_or_else(PoisonError::into_inner) = Arc::new(options);
        Ok(())
    }

    /// Saves new storage settings, used from the server's next start.
    ///
    /// # Errors
    /// The file cannot be written; the saved settings are then unchanged.
    pub fn save_storage(&self, options: StorageOptions) -> Result<(), ConfigError> {
        save(&self.config_dir.join(STORAGE_FILE), &options)?;
        *self.storage.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(options);
        Ok(())
    }

    /// Saves and applies a new network configuration (base URL normalized).
    ///
    /// # Errors
    /// The file cannot be written; the live configuration is then unchanged.
    pub fn save_network(&self, mut config: NetworkConfiguration) -> Result<(), ConfigError> {
        config.base_url = config_defaults::normalize_base_url(&config.base_url);
        save(&self.config_dir.join(NETWORK_FILE), &config)?;
        *self.network.write().unwrap_or_else(PoisonError::into_inner) = Network::new(config);
        Ok(())
    }
}

/// Reads `path` over `defaults`, or writes `defaults` there if it is missing.
fn load<T: Serialize + DeserializeOwned>(path: &Path, defaults: &T) -> Result<T, ConfigError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            save(path, defaults)?;
            return to_owned_value(path, defaults);
        }
        Err(source) => {
            return Err(ConfigError::Io {
                path: path.to_path_buf(),
                source,
            });
        }
    };
    parse_over(path, &text, defaults)
}

/// `text`, the file at `path`, over `defaults`.
fn parse_over<T: Serialize + DeserializeOwned>(
    path: &Path,
    text: &str,
    defaults: &T,
) -> Result<T, ConfigError> {
    let parse_error = |source| ConfigError::Parse {
        path: path.to_path_buf(),
        source,
    };
    let file: Table = text.parse::<Table>().map_err(parse_error)?;
    let mut merged = to_table(path, defaults)?;
    merge(&mut merged, file);
    Value::Table(merged).try_into::<T>().map_err(parse_error)
}

/// How by-name ids read names under `server`: ignoring case when they are
/// normalized (`EnableNormalizedItemByNameIds`) or item ids ignore case
/// (`EnableCaseSensitiveItemIds` off), as `GetNewItemIdInternal` lowers
/// the key for either.
#[must_use]
pub fn by_name_path_case(server: &ServerConfiguration) -> PathCase {
    PathCase::from_sensitive(
        !server.enable_normalized_item_by_name_ids && server.enable_case_sensitive_item_ids,
    )
}

/// The `CachePath` the server configuration in `config_dir` names, when
/// it names one, read without writing anything: the server takes its
/// cache folder from it at start, before the configuration is opened. A
/// file that does not parse names none (opening it reports why).
#[must_use]
pub fn configured_cache_path(config_dir: &Path) -> Option<String> {
    let path = config_dir.join(SERVER_FILE);
    let text = fs::read_to_string(&path).ok()?;
    let server: ServerConfiguration =
        parse_over(&path, &text, &config_defaults::server_configuration()).ok()?;
    server
        .cache_path
        .filter(|cache_path| !cache_path.trim().is_empty())
}

/// `value` round-tripped through TOML (so a fresh store equals a reload).
fn to_owned_value<T: Serialize + DeserializeOwned>(
    path: &Path,
    value: &T,
) -> Result<T, ConfigError> {
    Value::Table(to_table(path, value)?)
        .try_into::<T>()
        .map_err(|source| ConfigError::Parse {
            path: path.to_path_buf(),
            source,
        })
}

fn to_table<T: Serialize>(path: &Path, value: &T) -> Result<Table, ConfigError> {
    Table::try_from(value).map_err(|source| ConfigError::Serialize {
        path: path.to_path_buf(),
        source,
    })
}

/// Overlays `file` onto `base`, merging nested tables key by key.
fn merge(base: &mut Table, file: Table) {
    for (key, value) in file {
        match (base.get_mut(&key), value) {
            (Some(Value::Table(existing)), Value::Table(overlay)) => merge(existing, overlay),
            (_, value) => {
                base.insert(key, value);
            }
        }
    }
}

/// Writes `value` to `path` through a temporary file and a rename, so a
/// crash never leaves a half-written file. The file is the server's user's
/// alone ([`write_private`]): some hold secrets (`denkeeper.toml`).
fn save<T: Serialize>(path: &Path, value: &T) -> Result<(), ConfigError> {
    let text = toml::to_string_pretty(value).map_err(|source| ConfigError::Serialize {
        path: path.to_path_buf(),
        source,
    })?;
    let io_error = |source| ConfigError::Io {
        path: path.to_path_buf(),
        source,
    };
    let temporary = path.with_extension("toml.tmp");
    write_private(&temporary, text.as_bytes()).map_err(io_error)?;
    fs::rename(&temporary, path).map_err(io_error)
}

/// Writes `contents` to `path` (made, or emptied), readable and writable
/// by the server's user alone on Unix (mode 0600, whatever the umask; a
/// file already there is given that mode before it is written), so
/// settings holding secrets and password-reset PINs are not left for
/// other local users to read.
///
/// # Errors
/// The file cannot be made or written.
pub(crate) fn write_private(path: &Path, contents: &[u8]) -> io::Result<()> {
    use std::io::Write as _;

    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    file.write_all(contents)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_files_are_created_with_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::open(dir.path()).unwrap();
        assert_eq!(store.server().cors_hosts, ["*"]);
        assert_eq!(store.network().internal_http_port, 8096);
        assert!(dir.path().join("system.toml").exists());
        assert!(dir.path().join("network.toml").exists());
        let reopened = ConfigStore::open(dir.path()).unwrap();
        assert_eq!(*reopened.server(), *store.server());
    }

    #[test]
    fn by_name_ids_ignore_case_when_item_ids_do() {
        let mut server = config_defaults::server_configuration();
        let case = |server: &ServerConfiguration| by_name_path_case(server);
        server.enable_normalized_item_by_name_ids = true;
        assert_eq!(case(&server), PathCase::Insensitive, "normalized");
        server.enable_normalized_item_by_name_ids = false;
        server.enable_case_sensitive_item_ids = true;
        assert_eq!(case(&server), PathCase::Sensitive);
        server.enable_case_sensitive_item_ids = false;
        assert_eq!(case(&server), PathCase::Insensitive, "item ids ignore case");
    }

    #[test]
    fn the_cache_path_is_read_without_writing() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(configured_cache_path(dir.path()), None);
        assert!(!dir.path().join("system.toml").exists(), "nothing written");
        fs::write(dir.path().join("system.toml"), "CachePath = \" \"\n").unwrap();
        assert_eq!(configured_cache_path(dir.path()), None, "blank names none");
        fs::write(
            dir.path().join("system.toml"),
            "CachePath = \"/srv/cache\"\n",
        )
        .unwrap();
        assert_eq!(
            configured_cache_path(dir.path()).as_deref(),
            Some("/srv/cache")
        );
    }

    #[test]
    fn partial_files_keep_jellyfin_defaults_for_missing_keys() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("system.toml"), "ServerName = \"Den\"\n").unwrap();
        fs::write(dir.path().join("network.toml"), "BaseUrl = \"jellyfin/\"\n").unwrap();
        let store = ConfigStore::open(dir.path()).unwrap();
        assert_eq!(store.server().server_name, "Den");
        assert_eq!(store.server().cors_hosts, ["*"]);
        assert_eq!(store.server().trickplay_options.interval, 10_000);
        assert_eq!(store.network().base_url, "/jellyfin");
        assert_eq!(store.network().internal_http_port, 8096);
    }

    #[test]
    fn saves_persist_and_apply() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::open(dir.path()).unwrap();
        let mut config = (*store.server()).clone();
        config.is_startup_wizard_completed = true;
        store.save_server(config).unwrap();
        assert!(store.server().is_startup_wizard_completed);
        assert!(
            ConfigStore::open(dir.path())
                .unwrap()
                .server()
                .is_startup_wizard_completed
        );
    }

    #[test]
    fn encoding_reads_see_saves_and_edits() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::open(dir.path()).unwrap();
        assert_eq!(store.encoding().unwrap().h264_crf, 0, "no file: defaults");
        for crf in [21, 22, 23] {
            // The same length each time, saved within one file time tick.
            let mut options = store.encoding().unwrap();
            options.h264_crf = crf;
            store.save_named("encoding", &options).unwrap();
            assert_eq!(store.encoding().unwrap().h264_crf, crf, "saved");
        }
        let path = dir.path().join(ENCODING_FILE);
        fs::write(&path, "H264Crf = 30\nH265Crf = 31\n").unwrap();
        let edited = store.encoding().unwrap();
        assert_eq!(
            (edited.h264_crf, edited.h265_crf),
            (30, 31),
            "edited by hand"
        );
        assert_eq!(store.encoding().unwrap().h264_crf, 30, "kept");
        fs::remove_file(&path).unwrap();
        assert_eq!(store.encoding().unwrap().h264_crf, 0, "removed");
    }

    #[cfg(unix)]
    #[test]
    fn files_are_written_for_the_servers_user_alone() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::open(dir.path()).unwrap();
        let mode = |name: &str| {
            fs::metadata(dir.path().join(name))
                .unwrap()
                .permissions()
                .mode()
                & 0o777
        };
        assert_eq!(mode("system.toml"), 0o600, "made at the start");
        // A file left readable by others, and a temporary one too.
        let readable = fs::Permissions::from_mode(0o644);
        fs::write(dir.path().join("denkeeper.toml"), "").unwrap();
        fs::set_permissions(dir.path().join("denkeeper.toml"), readable.clone()).unwrap();
        fs::write(dir.path().join("denkeeper.toml.tmp"), "").unwrap();
        fs::set_permissions(dir.path().join("denkeeper.toml.tmp"), readable).unwrap();
        store
            .save_named("denkeeper", &BrandingOptions::default())
            .unwrap();
        assert_eq!(mode("denkeeper.toml"), 0o600, "a save replaces the mode");
        assert!(!dir.path().join("denkeeper.toml.tmp").exists(), "renamed");
    }

    #[test]
    fn broken_files_are_errors() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("system.toml"), "ServerName = ").unwrap();
        let error = ConfigStore::open(dir.path()).unwrap_err();
        assert!(error.to_string().contains("system.toml"), "{error}");
    }
}
