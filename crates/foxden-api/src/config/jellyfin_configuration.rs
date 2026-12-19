//! `JellyfinConfiguration`: a Jellyfin installation's configuration XML
//! imported into our TOML files (ADR 0059, P18.2).
//!
//! Each file is read as the type its key stores (`XmlSerializer`'s
//! layout, `foxden_library::metadata::from_xml`) and saved through the
//! `ConfigStore`. Settings that name places on the old host (the cache
//! and metadata folders, the ffmpeg binary, the transcode folder) go
//! back to our defaults: this server keeps those itself.

use std::fs;
use std::io;
use std::path::Path;
use std::path::PathBuf;

use foxden_library::metadata::XmlValueError;
use foxden_model::generated::objects::EncodingOptions;
use foxden_model::generated::objects::LiveTvOptions;
use foxden_model::generated::objects::MetadataConfiguration;
use foxden_model::generated::objects::NetworkConfiguration;
use foxden_model::generated::objects::ServerConfiguration;
use foxden_model::generated::objects::SubtitleOptions;
use foxden_model::generated::objects::XbmcMetadataOptions;
use serde::de::DeserializeOwned;
use thiserror::Error;

use crate::BrandingOptions;
use crate::ConfigError;
use crate::ConfigStore;
use crate::config::config_defaults;

/// A configuration file read from a Jellyfin installation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConfigurationFile {
    System,
    Network,
    Branding,
    Encoding,
    Metadata,
    XbmcMetadata,
    Subtitles,
    LiveTv,
}

impl ConfigurationFile {
    const ALL: [Self; 8] = [
        Self::System,
        Self::Network,
        Self::Branding,
        Self::Encoding,
        Self::Metadata,
        Self::XbmcMetadata,
        Self::Subtitles,
        Self::LiveTv,
    ];

    /// Jellyfin's key: `<key>.xml` there, `<key>.toml` here.
    const fn key(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Network => "network",
            Self::Branding => "branding",
            Self::Encoding => "encoding",
            Self::Metadata => "metadata",
            Self::XbmcMetadata => "xbmcmetadata",
            Self::Subtitles => "subtitles",
            Self::LiveTv => "livetv",
        }
    }
}

/// A file left out on purpose.
struct LeftOut {
    file: &'static str,
    /// What the report says.
    reason: &'static str,
}

/// Files left out on purpose.
const LEFT_OUT: [LeftOut; 3] = [
    LeftOut {
        file: "database.xml",
        reason: "this server keeps its data in PostgreSQL",
    },
    LeftOut {
        file: "logging.default.json",
        reason: "this server configures its own logging",
    },
    LeftOut {
        file: "migrations.xml",
        reason: "Jellyfin's own migration state",
    },
];

/// A configuration file that cannot be imported.
#[derive(Debug, Error)]
pub enum ConfigurationImportError {
    /// The file cannot be read.
    #[error("reading {path}: {source}")]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    /// The file does not fit its settings type.
    #[error("{path} does not hold Jellyfin's settings: {source}")]
    Parse {
        path: PathBuf,
        #[source]
        source: XmlValueError,
    },
    /// Our TOML file cannot be written.
    #[error(transparent)]
    Save(#[from] ConfigError),
}

/// What an import did with a configuration folder.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JellyfinConfiguration {
    /// Files imported (`system.xml`, ...).
    pub imported: Vec<String>,
    /// Files left out, each with the reason.
    pub left_out: Vec<String>,
    /// Settings set back to our defaults, as `file: Setting`.
    pub reset: Vec<String>,
}

impl JellyfinConfiguration {
    /// Imports the configuration XML in `source` (Jellyfin's
    /// configuration folder) into `store`.
    ///
    /// # Errors
    /// A file cannot be read, does not hold its type's settings, or ours
    /// cannot be written. Files are imported in order; those before the
    /// failure stay imported.
    pub fn import(source: &Path, store: &ConfigStore) -> Result<Self, ConfigurationImportError> {
        let mut report = Self::default();
        for file in ConfigurationFile::ALL {
            let path = source.join(format!("{}.xml", file.key()));
            let Some(text) = read_optional(&path)? else {
                continue;
            };
            report.import_file(file, &path, &text, store)?;
            report.imported.push(format!("{}.xml", file.key()));
        }
        for left_out in LEFT_OUT {
            if source.join(left_out.file).is_file() {
                report
                    .left_out
                    .push(format!("{}: {}", left_out.file, left_out.reason));
            }
        }
        Ok(report)
    }

    fn import_file(
        &mut self,
        file: ConfigurationFile,
        path: &Path,
        text: &str,
        store: &ConfigStore,
    ) -> Result<(), ConfigurationImportError> {
        let key = file.key();
        match file {
            ConfigurationFile::System => {
                let mut server: ServerConfiguration = parse(path, text)?;
                let defaults = config_defaults::server_configuration();
                if server.metadata_path != defaults.metadata_path {
                    self.reset.push("system.xml: MetadataPath".to_owned());
                    server.metadata_path = defaults.metadata_path;
                }
                if server.cache_path != defaults.cache_path {
                    self.reset.push("system.xml: CachePath".to_owned());
                    server.cache_path = defaults.cache_path;
                }
                store.save_server(server)?;
            }
            ConfigurationFile::Network => {
                let network: NetworkConfiguration = parse(path, text)?;
                store.save_network(network)?;
            }
            ConfigurationFile::Branding => {
                let branding: BrandingOptions = parse(path, text)?;
                store.save_branding(branding)?;
            }
            ConfigurationFile::Encoding => {
                let mut encoding: EncodingOptions = parse(path, text)?;
                let defaults = config_defaults::encoding_options();
                if encoding.encoder_app_path != defaults.encoder_app_path
                    || encoding.encoder_app_path_display != defaults.encoder_app_path_display
                {
                    self.reset.push("encoding.xml: EncoderAppPath".to_owned());
                    encoding.encoder_app_path = defaults.encoder_app_path;
                    encoding.encoder_app_path_display = defaults.encoder_app_path_display;
                }
                if encoding.transcoding_temp_path != defaults.transcoding_temp_path {
                    self.reset
                        .push("encoding.xml: TranscodingTempPath".to_owned());
                    encoding.transcoding_temp_path = defaults.transcoding_temp_path;
                }
                store.save_named(key, &encoding)?;
            }
            ConfigurationFile::Metadata => {
                store.save_named(key, &parse::<MetadataConfiguration>(path, text)?)?
            }
            ConfigurationFile::XbmcMetadata => {
                store.save_named(key, &parse::<XbmcMetadataOptions>(path, text)?)?
            }
            ConfigurationFile::Subtitles => {
                store.save_named(key, &parse::<SubtitleOptions>(path, text)?)?
            }
            ConfigurationFile::LiveTv => {
                store.save_named(key, &parse::<LiveTvOptions>(path, text)?)?
            }
        }
        Ok(())
    }
}

/// The file's text, or `None` when Jellyfin never wrote it.
fn read_optional(path: &Path) -> Result<Option<String>, ConfigurationImportError> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(ConfigurationImportError::Read {
            path: path.to_owned(),
            source,
        }),
    }
}

fn parse<T: DeserializeOwned>(path: &Path, text: &str) -> Result<T, ConfigurationImportError> {
    foxden_library::metadata::from_xml(text).map_err(|source| ConfigurationImportError::Parse {
        path: path.to_owned(),
        source,
    })
}
