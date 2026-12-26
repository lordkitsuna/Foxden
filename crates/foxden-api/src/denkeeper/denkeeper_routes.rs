//! `/foxden/Denkeeper/Settings` (ADR 0081, our extension): an
//! administrator names the Denkeeper instance asked about missing
//! episodes, and its API key, which is stored but never answered.

use axum::Json;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use foxden_providers::DenkeeperClient;
use foxden_providers::DenkeeperError;
use foxden_providers::DenkeeperKey;
use reqwest::Url;
use schemars::JsonSchema;
use serde::Deserialize;
use serde::Serialize;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::ConfigError;
use crate::JsonBody;
use crate::JsonBodyRejection;
use crate::RequiresElevation;
use crate::config::named_configuration;
use crate::http::foxden_openapi;
use crate::http::foxden_openapi::Access;
use crate::http::foxden_openapi::AnswerDoc;
use crate::http::foxden_openapi::BodyDoc;
use crate::http::foxden_openapi::FoxdenDoc;

/// The configuration file's name: `denkeeper.toml`.
const SETTINGS_KEY: &str = "denkeeper";

/// The descriptions of these routes (`docs/foxden-openapi.json`).
pub const DENKEEPER_DOCS: &[FoxdenDoc] = &[
    FoxdenDoc {
        method: Method::GET,
        path: "/foxden/Denkeeper/Settings",
        summary: "The Denkeeper instance asked about missing episodes; the key is never answered.",
        access: Access::Administrator,
        query: &[],
        body: None,
        answers: &[AnswerDoc::json(
            200,
            "The settings.",
            foxden_openapi::schema::<SettingsDto>,
        )],
    },
    FoxdenDoc {
        method: Method::POST,
        path: "/foxden/Denkeeper/Settings",
        summary: "Sets the Denkeeper instance, checking that it answers and takes the key; an empty address removes the connection.",
        access: Access::Administrator,
        query: &[],
        body: Some(BodyDoc::Json(foxden_openapi::schema::<SettingsBody>)),
        answers: &[
            AnswerDoc::status(204, "Saved."),
            AnswerDoc::status(
                400,
                "An unusable address, no key (also when the address names another host, scheme or port than the stored one), or Denkeeper refused the key, redirected or cannot be reached.",
            ),
        ],
    },
];

/// The Denkeeper routes.
pub const DENKEEPER_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/foxden/Denkeeper/Settings",
        endpoint: |filter| routing::on(filter, settings),
    },
    ApiRoute {
        method: Method::POST,
        path: "/foxden/Denkeeper/Settings",
        endpoint: |filter| routing::on(filter, save_settings),
    },
];

/// The server's Denkeeper connection (`denkeeper.toml`). No `Debug`: it
/// holds the key.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct DenkeeperSettings {
    /// The instance's address, such as `https://denkeeper.example.org`;
    /// empty: no connection.
    pub address: String,
    pub api_key: String,
}

impl DenkeeperSettings {
    /// A client for the instance, if one is named.
    ///
    /// # Errors
    /// The stored address or key cannot make requests.
    pub fn client(
        &self,
        http: &reqwest::Client,
    ) -> Result<Option<DenkeeperClient>, DenkeeperError> {
        if self.address.is_empty() || self.api_key.is_empty() {
            return Ok(None);
        }
        let key = DenkeeperKey::new(self.api_key.clone());
        DenkeeperClient::try_new(http, &self.address, &key).map(Some)
    }
}

/// The settings on the wire.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
struct SettingsDto {
    address: String,
    /// Whether a key is stored (it is never answered).
    has_api_key: bool,
}

/// Settings to save (no `Debug`: it holds the key).
#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
struct SettingsBody {
    #[serde(default)]
    address: String,
    /// A new key; empty or absent keeps the stored one, unless the
    /// address names another scheme, host or port.
    #[serde(default)]
    api_key: Option<String>,
}

/// The settings saved, or the defaults.
///
/// # Errors
/// The file cannot be read.
pub(crate) fn load_settings(state: &AppState) -> Result<DenkeeperSettings, ConfigError> {
    state
        .config
        .named(SETTINGS_KEY, &DenkeeperSettings::default())
}

/// The settings saved, or the defaults, read on a blocking thread.
///
/// # Errors
/// The file cannot be read.
pub(crate) async fn read_settings(state: &AppState) -> Result<DenkeeperSettings, ApiError> {
    let reading = state.clone();
    tokio::task::spawn_blocking(move || load_settings(&reading))
        .await
        .map_err(|error| ApiError::Internal(format!("reading {SETTINGS_KEY}.toml: {error}")))?
        .map_err(|error| ApiError::Internal(format!("reading {SETTINGS_KEY}.toml: {error}")))
}

/// Whether `stored` and `new` name the same scheme, host and port: a
/// stored key may go on to the new address only then.
fn same_origin(stored: &str, new: &str) -> bool {
    match (Url::parse(stored), Url::parse(new)) {
        (Ok(stored), Ok(new)) => stored.origin().is_tuple() && stored.origin() == new.origin(),
        _ => false,
    }
}

/// `GET /foxden/Denkeeper/Settings`.
async fn settings(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
) -> Result<Response, ApiError> {
    let settings = read_settings(&state).await?;
    let dto = SettingsDto {
        has_api_key: !settings.api_key.is_empty(),
        address: settings.address,
    };
    Ok(Json(dto).into_response())
}

/// `POST /foxden/Denkeeper/Settings` (204): an empty address removes
/// the connection and its key; otherwise an http(s) address and a key
/// (the stored one when none is given, if the address keeps its scheme,
/// host and port) that Denkeeper's status route accepts, else 400.
async fn save_settings(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    body: Result<JsonBody<SettingsBody>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let JsonBody(body) = body.map_err(|rejection| rejection.for_parameter("settings"))?;
    let address = body.address.trim().to_owned();
    let settings = if address.is_empty() {
        DenkeeperSettings::default()
    } else {
        let typed = body.api_key.as_deref().map(str::trim).unwrap_or_default();
        let api_key = if typed.is_empty() {
            let stored = read_settings(&state).await?;
            if !stored.api_key.is_empty() && !same_origin(&stored.address, &address) {
                // The stored key is not sent to a host it was not made for.
                return Err(refused(
                    "ApiKey",
                    "Enter the API key again: the saved key only goes to the server it was saved for.",
                ));
            }
            stored.api_key
        } else {
            typed.to_owned()
        };
        if api_key.is_empty() {
            return Err(refused("ApiKey", "The Denkeeper API key is required."));
        }
        let settings = DenkeeperSettings { address, api_key };
        let client = match settings.client(&state.denkeeper.http) {
            Ok(Some(client)) => client,
            Ok(None) => return Err(refused("Address", "The address is required.")),
            Err(error) => return Err(refused("Address", &error.to_string())),
        };
        if let Err(error) = client.status().await {
            return Err(refused("Address", &error.to_string()));
        }
        settings
    };
    state
        .config
        .save_named(SETTINGS_KEY, &settings)
        .map_err(named_configuration::save_error)?;
    state.denkeeper.episodes.forget();
    Ok(StatusCode::NO_CONTENT.into_response())
}

fn refused(field: &str, problem: &str) -> ApiError {
    ApiError::Validation(vec![(field.to_owned(), vec![problem.to_owned()])])
}
