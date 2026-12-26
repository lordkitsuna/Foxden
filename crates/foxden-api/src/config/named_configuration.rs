//! `NamedConfiguration`: the configurations `/System/Configuration/{key}`
//! reaches (Jellyfin's `IConfigurationFactory` stores), with their
//! defaults, storage and the checks Jellyfin runs before saving.

use std::path::Path;

use axum::http::StatusCode;
use foxden_model::generated::objects::DatabaseConfigurationOptions;
use foxden_model::generated::objects::EncodingOptions;
use foxden_model::generated::objects::LiveTvOptions;
use foxden_model::generated::objects::MetadataConfiguration;
use foxden_model::generated::objects::NetworkConfiguration;
use foxden_model::generated::objects::SubtitleOptions;
use foxden_model::generated::objects::XbmcMetadataOptions;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::ApiError;
use crate::AppState;
use crate::BrandingOptions;
use crate::config::config_defaults;
use crate::config::config_store::ConfigError;
use crate::http::json_overlay;

/// A named configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NamedConfiguration {
    Network,
    Encoding,
    Branding,
    Metadata,
    XbmcMetadata,
    Subtitles,
    LiveTv,
    Database,
}

impl NamedConfiguration {
    const ALL: [Self; 8] = [
        Self::Network,
        Self::Encoding,
        Self::Branding,
        Self::Metadata,
        Self::XbmcMetadata,
        Self::Subtitles,
        Self::LiveTv,
        Self::Database,
    ];

    /// The configuration with this key, ignoring case.
    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|named| named.key().eq_ignore_ascii_case(key))
    }

    /// Jellyfin's key (also the file name without `.toml`).
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Network => "network",
            Self::Encoding => "encoding",
            Self::Branding => "branding",
            Self::Metadata => "metadata",
            Self::XbmcMetadata => "xbmcmetadata",
            Self::Subtitles => "subtitles",
            Self::LiveTv => "livetv",
            Self::Database => "database",
        }
    }

    /// The current configuration as JSON.
    ///
    /// # Errors
    /// Its file cannot be read.
    pub fn read(self, state: &AppState) -> Result<Value, ApiError> {
        let config = &state.config;
        match self {
            Self::Network => to_json(&*config.network()),
            Self::Branding => to_json(&*config.branding()),
            Self::Encoding => {
                let mut options = self.stored(state, &config_defaults::encoding_options())?;
                // `SetFFmpegPath` records the binary it found here.
                options.encoder_app_path_display = state
                    .media
                    .ffmpeg
                    .as_ref()
                    .map(|found| found.ffmpeg.display().to_string());
                to_json(&options)
            }
            Self::Metadata => {
                to_json(&self.stored(state, &config_defaults::metadata_configuration())?)
            }
            Self::XbmcMetadata => {
                to_json(&self.stored(state, &config_defaults::xbmc_metadata_options())?)
            }
            Self::Subtitles => to_json(&self.stored(state, &config_defaults::subtitle_options())?),
            Self::LiveTv => to_json(&self.stored(state, &config_defaults::live_tv_options())?),
            Self::Database => {
                to_json(&self.stored(state, &config_defaults::database_configuration_options())?)
            }
        }
    }

    /// Reads `body` over the type's defaults (a property it leaves out
    /// takes its constructor default, as `System.Text.Json` does), checks
    /// it and saves it.
    ///
    /// # Errors
    /// The body does not fit the type (400), a check fails, or the file
    /// cannot be written.
    pub fn save(self, state: &AppState, body: Value) -> Result<(), ApiError> {
        let config = &state.config;
        match self {
            Self::Network => {
                let network: NetworkConfiguration =
                    parse(&config_defaults::network_configuration(), body)?;
                config.save_network(network).map_err(save_error)
            }
            Self::Branding => {
                let mut branding: BrandingOptions = parse(&BrandingOptions::default(), body)?;
                // Only the splash screen upload sets the location: a posted
                // one would make its delete remove, and its anonymous GET
                // serve, any file (audit 2026-12-25).
                branding
                    .splashscreen_location
                    .clone_from(&config.branding().splashscreen_location);
                config.save_branding(branding).map_err(save_error)
            }
            Self::Encoding => {
                let defaults = config_defaults::encoding_options();
                let options: EncodingOptions = parse(&defaults, body)?;
                let current = self.stored(state, &defaults)?;
                check_encoding(&current, &options)?;
                self.store(state, &options)
            }
            Self::Metadata => self.parse_and_store::<MetadataConfiguration>(
                state,
                &config_defaults::metadata_configuration(),
                body,
            ),
            Self::XbmcMetadata => self.parse_and_store::<XbmcMetadataOptions>(
                state,
                &config_defaults::xbmc_metadata_options(),
                body,
            ),
            Self::Subtitles => self.parse_and_store::<SubtitleOptions>(
                state,
                &config_defaults::subtitle_options(),
                body,
            ),
            Self::LiveTv => self.parse_and_store::<LiveTvOptions>(
                state,
                &config_defaults::live_tv_options(),
                body,
            ),
            Self::Database => self.parse_and_store::<DatabaseConfigurationOptions>(
                state,
                &config_defaults::database_configuration_options(),
                body,
            ),
        }
    }

    fn stored<T: Serialize + DeserializeOwned>(
        self,
        state: &AppState,
        defaults: &T,
    ) -> Result<T, ApiError> {
        state
            .config
            .named(self.key(), defaults)
            .map_err(|error| ApiError::Internal(error.to_string()))
    }

    fn store<T: Serialize>(self, state: &AppState, value: &T) -> Result<(), ApiError> {
        state
            .config
            .save_named(self.key(), value)
            .map_err(save_error)
    }

    fn parse_and_store<T: Serialize + DeserializeOwned>(
        self,
        state: &AppState,
        defaults: &T,
        body: Value,
    ) -> Result<(), ApiError> {
        let value: T = parse(defaults, body)?;
        self.store(state, &value)
    }
}

/// `body` read over `defaults` (`ArgumentException` → 400 when it does
/// not fit).
///
/// # Errors
/// The merged JSON does not deserialize as `T`.
pub fn parse<T: Serialize + DeserializeOwned>(defaults: &T, body: Value) -> Result<T, ApiError> {
    let mut merged =
        serde_json::to_value(defaults).map_err(|error| ApiError::Internal(error.to_string()))?;
    json_overlay::overlay(&mut merged, body);
    T::deserialize(foxden_model::lenient::Lenient::new(merged)).map_err(|error| {
        tracing::debug!(%error, "configuration body does not fit");
        ApiError::Exception(StatusCode::BAD_REQUEST)
    })
}

/// `EncodingConfigurationStore.Validate`: a new transcode folder must
/// exist (`DirectoryNotFoundException`, 404) and the encoder path cannot
/// change (`InvalidOperationException`, 500).
fn check_encoding(current: &EncodingOptions, new: &EncodingOptions) -> Result<(), ApiError> {
    if let Some(path) = new
        .transcoding_temp_path
        .as_deref()
        .filter(|path| !path.trim().is_empty())
        && current.transcoding_temp_path.as_deref() != Some(path)
        && !Path::new(path).is_dir()
    {
        return Err(ApiError::Exception(StatusCode::NOT_FOUND));
    }
    if let Some(path) = new
        .encoder_app_path
        .as_deref()
        .filter(|path| !path.trim().is_empty())
        && current.encoder_app_path.as_deref() != Some(path)
    {
        return Err(ApiError::Internal(
            "Unable to update encoder app path.".to_owned(),
        ));
    }
    Ok(())
}

fn to_json<T: Serialize>(value: &T) -> Result<Value, ApiError> {
    serde_json::to_value(value).map_err(|error| ApiError::Internal(error.to_string()))
}

/// A configuration file that cannot be written (500).
pub fn save_error(error: ConfigError) -> ApiError {
    ApiError::Internal(format!("saving the configuration: {error}"))
}
