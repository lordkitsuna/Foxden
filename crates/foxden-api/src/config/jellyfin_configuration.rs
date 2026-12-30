//! `JellyfinConfiguration`: a Jellyfin installation's configuration XML
//! imported into our TOML files (ADR 0059, P18.2).
//!
//! Each file is read as the type its key stores (`XmlSerializer`'s
//! layout, `foxden_library::metadata::from_xml`) and saved through the
//! `ConfigStore`. Settings that name places on the old host (the cache
//! and metadata folders, the ffmpeg binary, the transcode folder) go
//! back to our defaults: this server keeps those itself. A setting the
//! file leaves out takes the type's constructor default, as
//! `XmlSerializer` reads it: Jellyfin rewrites `system.xml` whole at each
//! start, but not the named configurations (`encoding.xml`, ...), so a
//! file from an older release lacks the settings added since.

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
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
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
                let defaults = config_defaults::server_configuration();
                let mut server: ServerConfiguration = parse(path, text, &defaults)?;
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
                let network: NetworkConfiguration =
                    parse(path, text, &config_defaults::network_configuration())?;
                store.save_network(network)?;
            }
            ConfigurationFile::Branding => {
                let branding: BrandingOptions = parse(path, text, &BrandingOptions::default())?;
                store.save_branding(branding)?;
            }
            ConfigurationFile::Encoding => {
                let defaults = config_defaults::encoding_options();
                let mut encoding: EncodingOptions = parse(path, text, &defaults)?;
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
                let defaults = config_defaults::metadata_configuration();
                store.save_named(key, &parse::<MetadataConfiguration>(path, text, &defaults)?)?;
            }
            ConfigurationFile::XbmcMetadata => {
                let defaults = config_defaults::xbmc_metadata_options();
                store.save_named(key, &parse::<XbmcMetadataOptions>(path, text, &defaults)?)?;
            }
            ConfigurationFile::Subtitles => {
                let defaults = config_defaults::subtitle_options();
                store.save_named(key, &parse::<SubtitleOptions>(path, text, &defaults)?)?;
            }
            ConfigurationFile::LiveTv => {
                let defaults = config_defaults::live_tv_options();
                store.save_named(key, &parse::<LiveTvOptions>(path, text, &defaults)?)?;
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

/// The file read as `T`, over `defaults` for the settings it leaves out
/// (the root's child elements name the settings it has; a nil one is
/// `null`). Lists and nested settings it has are taken whole.
fn parse<T: Serialize + DeserializeOwned>(
    path: &Path,
    text: &str,
    defaults: &T,
) -> Result<T, ConfigurationImportError> {
    let parse_error = |source| ConfigurationImportError::Parse {
        path: path.to_owned(),
        source,
    };
    let to_json_error = |error: serde_json::Error| parse_error(XmlValueError(error.to_string()));
    let read: T = foxden_library::metadata::from_xml(text).map_err(parse_error)?;
    let mut merged = serde_json::to_value(defaults).map_err(to_json_error)?;
    let (Some(merged_fields), Value::Object(read_fields)) = (
        merged.as_object_mut(),
        serde_json::to_value(&read).map_err(to_json_error)?,
    ) else {
        return Ok(read);
    };
    let roots = foxden_library::metadata::parse_roots(text);
    if let Some(root) = roots.first() {
        for element in root.elements() {
            let nil = element
                .attributes
                .iter()
                .any(|attribute| attribute.name.ends_with(":nil") && attribute.value == "true");
            let value = if nil {
                Some(Value::Null)
            } else {
                read_fields.get(&element.name).cloned()
            };
            if let Some(value) = value {
                merged_fields.insert(element.name.clone(), value);
            }
        }
    }
    T::deserialize(foxden_model::lenient::Lenient::new(merged)).map_err(to_json_error)
}
