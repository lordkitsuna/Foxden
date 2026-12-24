//! `ConfigurationController` (`Jellyfin.Api/Controllers/ConfigurationController.cs`):
//! the server configuration, the named configurations, the default
//! metadata options and the branding update.

use std::fs;
use std::path::Path;

use axum::extract::Path as RoutePath;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing;
use foxden_model::generated::objects::BrandingOptionsDto;
use foxden_model::generated::objects::ServerConfiguration;
use serde_json::Value;
use uuid::Uuid;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::DefaultPolicy;
use crate::JsonBody;
use crate::JsonBodyRejection;
use crate::Negotiation;
use crate::RequiresElevation;
use crate::config::config_defaults;
use crate::config::named_configuration;
use crate::config::named_configuration::NamedConfiguration;
use crate::config::transcode_folder;
use crate::library::media_folders;
use crate::users::user_checks;

/// The Configuration routes.
pub const CONFIGURATION_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/System/Configuration",
        endpoint: |filter| routing::on(filter, configuration),
    },
    ApiRoute {
        method: Method::POST,
        path: "/System/Configuration",
        endpoint: |filter| routing::on(filter, update_configuration),
    },
    ApiRoute {
        method: Method::GET,
        path: "/System/Configuration/{key}",
        endpoint: |filter| routing::on(filter, named),
    },
    ApiRoute {
        method: Method::POST,
        path: "/System/Configuration/{key}",
        endpoint: |filter| routing::on(filter, update_named),
    },
    ApiRoute {
        method: Method::GET,
        path: "/System/Configuration/MetadataOptions/Default",
        endpoint: |filter| routing::on(filter, default_metadata_options),
    },
    ApiRoute {
        method: Method::POST,
        path: "/System/Configuration/Branding",
        endpoint: |filter| routing::on(filter, update_branding),
    },
];

/// `GET /System/Configuration/branding` reaches the named configuration
/// in ASP.NET, which matches routes by method before preferring the
/// literal `Branding` segment; axum would answer 405, so the literal path
/// gets a GET of its own.
pub const HIDDEN_CONFIGURATION_ROUTES: &[ApiRoute] = &[ApiRoute {
    method: Method::GET,
    path: "/System/Configuration/Branding",
    endpoint: |filter| routing::on(filter, branding),
}];

/// `GET /System/Configuration`: the server configuration, for
/// administrators (stricter than Jellyfin, which shows it to every user:
/// it holds paths and server settings no client needs).
async fn configuration(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    negotiation.json(&*state.config.server())
}

/// `POST /System/Configuration` (`ReplaceConfiguration`): the whole
/// configuration, properties left out taking their defaults; a changed
/// cache or metadata path must exist (404), be apart from the library
/// folders (400, Jellyfin has no such check) and be writable.
async fn update_configuration(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    body: Result<JsonBody<Value>, JsonBodyRejection>,
) -> Result<StatusCode, ApiError> {
    let JsonBody(body) = body.map_err(|rejection| rejection.for_parameter("configuration"))?;
    let new: ServerConfiguration =
        named_configuration::parse(&config_defaults::server_configuration(), body)?;
    let current = state.config.server();
    let locations = media_folders::locations(&state).await?;
    let changes = [
        FolderChange {
            field: "CachePath",
            current: current.cache_path.as_deref(),
            new: new.cache_path.as_deref(),
        },
        FolderChange {
            field: "MetadataPath",
            current: Some(&current.metadata_path),
            new: Some(&new.metadata_path),
        },
    ];
    for change in &changes {
        check_folder(change, &locations)?;
    }
    state
        .config
        .save_server(new)
        .map_err(named_configuration::save_error)?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /System/Configuration/{key}`: 404 for a key no store has
/// (`ResourceNotFoundException`). Stricter than Jellyfin, users who are
/// not administrators get only `branding` and `encoding` (which
/// jellyfin-web's video player reads for its fallback font), the latter
/// without its paths and devices; other keys are 403.
async fn named(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    RoutePath(key): RoutePath<String>,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let Some(named) = NamedConfiguration::from_key(&key) else {
        return Err(ApiError::Exception(StatusCode::NOT_FOUND));
    };
    let mut configuration = named.read(&state)?;
    if !user_checks::is_admin(&authorized.auth.info) {
        match named {
            NamedConfiguration::Branding => {}
            NamedConfiguration::Encoding => hide_machine_details(&mut configuration),
            _ => return Err(ApiError::Exception(StatusCode::FORBIDDEN)),
        }
    }
    negotiation.json(&configuration)
}

/// Clears the encoding options that describe the machine (paths and
/// devices).
fn hide_machine_details(encoding: &mut Value) {
    const HIDDEN: [&str; 6] = [
        "TranscodingTempPath",
        "FallbackFontPath",
        "EncoderAppPath",
        "EncoderAppPathDisplay",
        "VaapiDevice",
        "QsvDevice",
    ];
    if let Some(fields) = encoding.as_object_mut() {
        for name in HIDDEN {
            if let Some(value) = fields.get_mut(name) {
                *value = Value::Null;
            }
        }
    }
}

/// The hidden `GET /System/Configuration/Branding`.
async fn branding(
    authorized: Authorized<DefaultPolicy>,
    state: State<AppState>,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    named(
        authorized,
        state,
        RoutePath("branding".to_owned()),
        negotiation,
    )
    .await
}

/// `POST /System/Configuration/{key}`: a key no store has is Jellyfin's
/// `InvalidOperationException` (500).
async fn update_named(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    RoutePath(key): RoutePath<String>,
    body: Result<JsonBody<Value>, JsonBodyRejection>,
) -> Result<StatusCode, ApiError> {
    let JsonBody(body) = body.map_err(|rejection| rejection.for_parameter("configuration"))?;
    let Some(named) = NamedConfiguration::from_key(&key) else {
        return Err(ApiError::Internal(format!(
            "no configuration store has the key {key}"
        )));
    };
    if named == NamedConfiguration::Encoding {
        check_transcode_folder(&state, &body).await?;
    }
    named.save(&state, body)?;
    Ok(StatusCode::NO_CONTENT)
}

/// A new `TranscodingTempPath` in an encoding body must pass
/// `transcode_folder::problems` (400 with the reasons; Jellyfin has no
/// such check).
async fn check_transcode_folder(state: &AppState, body: &Value) -> Result<(), ApiError> {
    let Some(folder) = body
        .get("TranscodingTempPath")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|folder| !folder.is_empty())
    else {
        return Ok(());
    };
    let current = state
        .config
        .encoding()
        .ok()
        .and_then(|options| options.transcoding_temp_path);
    if current.as_deref() == Some(folder) {
        return Ok(());
    }
    let libraries = state.database.libraries().all().await?;
    let mut locations = Vec::new();
    for library in &libraries {
        locations.extend(library.locations());
    }
    let problems =
        transcode_folder::problems(Path::new(folder), &locations, &state.environment.paths);
    if problems.is_empty() {
        Ok(())
    } else {
        Err(ApiError::Validation(vec![(
            "TranscodingTempPath".to_owned(),
            problems,
        )]))
    }
}

/// `GET /System/Configuration/MetadataOptions/Default`: `new MetadataOptions()`.
async fn default_metadata_options(
    _: Authorized<RequiresElevation>,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    negotiation.json(&config_defaults::default_metadata_options())
}

/// `POST /System/Configuration/Branding`: disclaimer, CSS and the splash
/// screen switch; the uploaded splash screen stays.
async fn update_branding(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    body: Result<JsonBody<BrandingOptionsDto>, JsonBodyRejection>,
) -> Result<StatusCode, ApiError> {
    let JsonBody(dto) = body.map_err(|rejection| rejection.for_parameter("configuration"))?;
    let mut branding = (*state.config.branding()).clone();
    branding.login_disclaimer = dto.login_disclaimer;
    branding.custom_css = dto.custom_css;
    branding.splashscreen_enabled = dto.splashscreen_enabled;
    state
        .config
        .save_branding(branding)
        .map_err(named_configuration::save_error)?;
    Ok(StatusCode::NO_CONTENT)
}

/// A folder setting in a configuration being saved.
struct FolderChange<'a> {
    field: &'static str,
    current: Option<&'a str>,
    new: Option<&'a str>,
}

/// `ValidateCachePath` / `ValidateMetadataPath`: a new non-blank path
/// must be a folder (`DirectoryNotFoundException`, 404) apart from every
/// library folder in `locations` (400: the probe below would write into
/// the media) that this server can write to (`EnsureWriteAccess`, 500
/// otherwise).
fn check_folder(change: &FolderChange<'_>, locations: &[String]) -> Result<(), ApiError> {
    let Some(new) = change.new.filter(|path| !path.trim().is_empty()) else {
        return Ok(());
    };
    if change.current.unwrap_or_default() == new {
        return Ok(());
    }
    let folder = Path::new(new);
    if !folder.is_dir() {
        return Err(ApiError::Exception(StatusCode::NOT_FOUND));
    }
    if let Some(location) = media_folders::overlapping(folder, locations) {
        return Err(ApiError::Validation(vec![(
            change.field.to_owned(),
            vec![format!(
                "The folder overlaps the library folder {location}, which the server only reads."
            )],
        )]));
    }
    let probe = folder.join(Uuid::new_v4().to_string());
    fs::write(&probe, "")
        .and_then(|()| fs::remove_file(&probe))
        .map_err(|error| ApiError::Internal(format!("{new} is not writable: {error}")))
}
