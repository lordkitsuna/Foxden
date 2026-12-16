//! `/foxden/Rustpiped/Settings` and `/foxden/Users/{userId}/Rustpiped` (ADR
//! 0010, our extension): an administrator names the rustpiped instance;
//! each user links their own rustpiped account with an API key, which
//! gives them a TV-shows library of their subscriptions that only they
//! see.

use axum::Json;
use axum::extract::Path;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use chrono::Utc;
use foxden_core::ItemId;
use foxden_core::LibraryType;
use foxden_db::RustpipedAccount;
use foxden_db::UserDetails;
use foxden_library::RowLibrarySettings;
use foxden_model::JfDateTime;
use foxden_model::JfGuid;
use foxden_providers::RustpipedClient;
use foxden_providers::RustpipedError;
use foxden_providers::RustpipedKey;
use schemars::JsonSchema;
use serde::Deserialize;
use serde::Serialize;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::ConfigError;
use crate::DefaultPolicy;
use crate::JsonBody;
use crate::JsonBodyRejection;
use crate::RequiresElevation;
use crate::collection_routes;
use crate::foxden_openapi;
use crate::foxden_openapi::Access;
use crate::foxden_openapi::AnswerDoc;
use crate::foxden_openapi::BodyDoc;
use crate::foxden_openapi::FoxdenDoc;
use crate::named_configuration;
use crate::rustpiped_sync;
use crate::user_checks;

/// The configuration file's name: `rustpiped.toml`.
const SETTINGS_KEY: &str = "rustpiped";

/// The name of a user's library of subscriptions.
const LIBRARY_NAME: &str = "Subscriptions";

/// The descriptions of these routes (`docs/foxden-openapi.json`).
pub const RUSTPIPED_DOCS: &[FoxdenDoc] = &[
    FoxdenDoc {
        method: Method::GET,
        path: "/foxden/Rustpiped/Settings",
        summary: "The rustpiped instance subscriptions come from.",
        access: Access::Administrator,
        query: &[],
        body: None,
        answers: &[AnswerDoc::json(
            200,
            "The settings.",
            foxden_openapi::schema::<RustpipedSettings>,
        )],
    },
    FoxdenDoc {
        method: Method::POST,
        path: "/foxden/Rustpiped/Settings",
        summary: "Sets the rustpiped instance subscriptions come from.",
        access: Access::Administrator,
        query: &[],
        body: Some(BodyDoc::Json(foxden_openapi::schema::<RustpipedSettings>)),
        answers: &[AnswerDoc::status(204, "Saved.")],
    },
    FoxdenDoc {
        method: Method::GET,
        path: "/foxden/Users/{userId}/Rustpiped",
        summary: "Whether a user's rustpiped account is linked.",
        access: Access::User,
        query: &[],
        body: None,
        answers: &[
            AnswerDoc::json(200, "The link.", foxden_openapi::schema::<LinkStatusDto>),
            AnswerDoc::status(403, "Another user's, and not an administrator."),
            AnswerDoc::status(404, "No such user."),
        ],
    },
    FoxdenDoc {
        method: Method::POST,
        path: "/foxden/Users/{userId}/Rustpiped",
        summary: "Links a user's rustpiped account (checking the key), creating their Subscriptions library.",
        access: Access::User,
        query: &[],
        body: Some(BodyDoc::Json(foxden_openapi::schema::<LinkBody>)),
        answers: &[
            AnswerDoc::json(200, "The link.", foxden_openapi::schema::<LinkStatusDto>),
            AnswerDoc::status(403, "Another user's, and not an administrator."),
            AnswerDoc::status(404, "No such user."),
            AnswerDoc::status(502, "rustpiped refused the key or cannot be reached."),
        ],
    },
    FoxdenDoc {
        method: Method::DELETE,
        path: "/foxden/Users/{userId}/Rustpiped",
        summary: "Unlinks a user's rustpiped account and removes their Subscriptions library.",
        access: Access::User,
        query: &[],
        body: None,
        answers: &[
            AnswerDoc::status(204, "Unlinked."),
            AnswerDoc::status(403, "Another user's, and not an administrator."),
            AnswerDoc::status(404, "No such user."),
        ],
    },
];

/// The rustpiped routes.
pub const RUSTPIPED_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/foxden/Rustpiped/Settings",
        endpoint: |filter| routing::on(filter, settings),
    },
    ApiRoute {
        method: Method::POST,
        path: "/foxden/Rustpiped/Settings",
        endpoint: |filter| routing::on(filter, save_settings),
    },
    ApiRoute {
        method: Method::GET,
        path: "/foxden/Users/{userId}/Rustpiped",
        endpoint: |filter| routing::on(filter, link_status),
    },
    ApiRoute {
        method: Method::POST,
        path: "/foxden/Users/{userId}/Rustpiped",
        endpoint: |filter| routing::on(filter, link),
    },
    ApiRoute {
        method: Method::DELETE,
        path: "/foxden/Users/{userId}/Rustpiped",
        endpoint: |filter| routing::on(filter, unlink),
    },
];

/// The server's rustpiped settings (`rustpiped.toml`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default, rename_all = "PascalCase")]
pub struct RustpipedSettings {
    /// The instance's address, such as `https://tube.example.org`;
    /// empty: no linking.
    pub address: String,
}

/// A user's link on the wire; the key is never sent back.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
struct LinkStatusDto {
    /// An administrator has named a rustpiped instance.
    available: bool,
    linked: bool,
    /// The user's library of subscriptions.
    library_id: Option<JfGuid>,
    linked_at: Option<JfDateTime>,
    last_sync: Option<JfDateTime>,
}

/// A link to make (no `Debug`: it holds the key).
#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
struct LinkBody {
    api_key: Option<String>,
}

/// The settings saved, or the defaults.
///
/// # Errors
/// The file cannot be read.
pub(crate) fn load_settings(state: &AppState) -> Result<RustpipedSettings, ConfigError> {
    state
        .config
        .named(SETTINGS_KEY, &RustpipedSettings::default())
}

fn rustpiped_settings(state: &AppState) -> Result<RustpipedSettings, ApiError> {
    load_settings(state)
        .map_err(|error| ApiError::Internal(format!("reading {SETTINGS_KEY}.toml: {error}")))
}

/// `GET /foxden/Rustpiped/Settings`.
async fn settings(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
) -> Result<Response, ApiError> {
    Ok(Json(rustpiped_settings(&state)?).into_response())
}

/// `POST /foxden/Rustpiped/Settings` (204): an http(s) address without
/// credentials, or empty; 400 otherwise.
async fn save_settings(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    body: Result<JsonBody<RustpipedSettings>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let JsonBody(mut settings) = body.map_err(|rejection| rejection.for_parameter("settings"))?;
    settings.address = settings.address.trim().to_owned();
    if !settings.address.is_empty() {
        let key = RustpipedKey::new("check".to_owned());
        if let Err(error) = RustpipedClient::try_new(&state.rustpiped_http, &settings.address, &key)
        {
            return Err(refused("Address", &error.to_string()));
        }
    }
    state
        .config
        .save_named(SETTINGS_KEY, &settings)
        .map_err(named_configuration::save_error)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `GET /foxden/Users/{userId}/Rustpiped`: the user's link.
async fn link_status(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path(user_id): Path<String>,
) -> Result<Response, ApiError> {
    let user = allowed_user(&state, &authorized, &user_id).await?;
    let available = !rustpiped_settings(&state)?.address.is_empty();
    let account = state.database.rustpiped_accounts().get(user.id).await?;
    Ok(Json(status_dto(available, account.as_ref())).into_response())
}

/// `POST /foxden/Users/{userId}/Rustpiped`, body `{ApiKey}`: checks the key
/// against rustpiped, makes the user's library of subscriptions (or
/// keeps the one there is) and links. 400 when no instance is named or
/// rustpiped refuses the key, 502 when it cannot be asked.
async fn link(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path(user_id): Path<String>,
    body: Result<JsonBody<LinkBody>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let user = allowed_user(&state, &authorized, &user_id).await?;
    let JsonBody(body) = body.map_err(|rejection| rejection.for_parameter("link"))?;
    let key = body.api_key.as_deref().map(str::trim).unwrap_or_default();
    if key.is_empty() {
        return Err(refused("ApiKey", "The rustpiped API key is required."));
    }
    let address = rustpiped_settings(&state)?.address;
    if address.is_empty() {
        return Err(refused(
            "ApiKey",
            "An administrator has not set up rustpiped.",
        ));
    }
    if !key.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err(refused(
            "ApiKey",
            "The API key holds characters an API key cannot have.",
        ));
    }
    let key = RustpipedKey::new(key.to_owned());
    let client = RustpipedClient::try_new(&state.rustpiped_http, &address, &key)
        .map_err(|error| refused("ApiKey", &error.to_string()))?;
    check_key(&client).await?;
    let accounts = state.database.rustpiped_accounts();
    let library_id = match accounts
        .get(user.id)
        .await?
        .and_then(|account| account.library_id)
    {
        Some(id) => id,
        None => library_for(&state, &user).await?,
    };
    accounts.link(user.id, key.as_str(), library_id).await?;
    tracing::info!(user = %user.id, "a user linked rustpiped");
    // The library fills now rather than at the next scheduled sync.
    let syncing = state.clone();
    let user_id = user.id;
    tokio::spawn(async move {
        if let Err(error) = rustpiped_sync::sync_user(&syncing, user_id).await {
            tracing::warn!(user = %user_id, %error, "the first rustpiped sync failed");
        }
    });
    let account = accounts.get(user.id).await?;
    Ok(Json(status_dto(true, account.as_ref())).into_response())
}

/// `DELETE /foxden/Users/{userId}/Rustpiped` (204): unlinks and deletes the
/// library of subscriptions; 404 when not linked.
async fn unlink(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path(user_id): Path<String>,
) -> Result<Response, ApiError> {
    let user = allowed_user(&state, &authorized, &user_id).await?;
    let Some(account) = state.database.rustpiped_accounts().unlink(user.id).await? else {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    };
    if let Some(library_id) = account.library_id {
        foxden_library::delete_owned_library(&state.database, library_id)
            .await
            .map_err(|error| ApiError::Internal(error.to_string()))?;
    }
    tracing::info!(user = %user.id, "a user unlinked rustpiped");
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// Asks rustpiped for the key owner's subscriptions.
async fn check_key(client: &RustpipedClient) -> Result<(), ApiError> {
    match client.subscriptions().await {
        Ok(_) => Ok(()),
        Err(RustpipedError::Unauthorized) => {
            Err(refused("ApiKey", "rustpiped does not accept this API key."))
        }
        Err(error) if error.is_temporary() => {
            tracing::warn!(%error, "rustpiped could not check an API key");
            Err(ApiError::Exception(StatusCode::BAD_GATEWAY))
        }
        Err(error) => Err(refused("ApiKey", &error.to_string())),
    }
}

/// The TV-shows library only `user` sees: one they own already (left
/// by an earlier link that did not finish), else a new one.
async fn library_for(state: &AppState, user: &UserDetails) -> Result<ItemId, ApiError> {
    let owned = state.database.libraries().owned_by(user.id).await?;
    if let Some(library) = owned
        .into_iter()
        .find(|library| library.library_type == Some(LibraryType::TvShows))
    {
        return Ok(library.id);
    }
    let sort = collection_routes::sort_settings(state);
    let settings = RowLibrarySettings {
        data_dir: &state.environment.paths.data_dir,
        path_case: collection_routes::path_case(state),
        sort: &sort,
        now: Utc::now(),
    };
    let library = foxden_library::create_owned_library(
        &state.database,
        &settings,
        user.id,
        LIBRARY_NAME,
        LibraryType::TvShows,
    )
    .await
    .map_err(|error| ApiError::Internal(error.to_string()))?;
    Ok(library.id)
}

fn status_dto(available: bool, account: Option<&RustpipedAccount>) -> LinkStatusDto {
    LinkStatusDto {
        available,
        linked: account.is_some(),
        library_id: account
            .and_then(|account| account.library_id)
            .map(|id| JfGuid::from(id.as_uuid())),
        linked_at: account.map(|account| JfDateTime::from(account.linked_at)),
        last_sync: account
            .and_then(|account| account.synced_at)
            .map(JfDateTime::from),
    }
}

/// The route's user, when the caller is that user or an administrator
/// (403); 404 for an unknown user.
async fn allowed_user(
    state: &AppState,
    authorized: &Authorized<DefaultPolicy>,
    raw: &str,
) -> Result<UserDetails, ApiError> {
    let id = user_checks::route_guid("userId", raw)?;
    let user = user_checks::find_user(state, id)
        .await?
        .ok_or(ApiError::Status(StatusCode::NOT_FOUND))?;
    let info = &authorized.auth.info;
    if user_checks::principal_user_id(info) != user.id && !user_checks::is_admin(info) {
        return Err(ApiError::Status(StatusCode::FORBIDDEN));
    }
    Ok(user)
}

fn refused(field: &str, problem: &str) -> ApiError {
    ApiError::Validation(vec![(field.to_owned(), vec![problem.to_owned()])])
}
