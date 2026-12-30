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
use foxden_providers::RustpipedOrigin;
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
use crate::config::named_configuration;
use crate::http::foxden_openapi;
use crate::http::foxden_openapi::Access;
use crate::http::foxden_openapi::AnswerDoc;
use crate::http::foxden_openapi::BodyDoc;
use crate::http::foxden_openapi::FoxdenDoc;
use crate::items::collection_routes;
use crate::rustpiped::rustpiped_sync;
use crate::rustpiped::rustpiped_sync::LinkSyncs;
use crate::users::user_checks;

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
        summary: "Sets the rustpiped instance subscriptions come from; another scheme, host or port (or none) unlinks every user, whose keys were for the old one.",
        access: Access::Administrator,
        query: &[],
        body: Some(BodyDoc::Json(foxden_openapi::schema::<RustpipedSettings>)),
        answers: &[
            AnswerDoc::status(204, "Saved."),
            AnswerDoc::status(400, "Not an http(s) address, or one with credentials."),
        ],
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
            AnswerDoc::status(
                400,
                "No key, no rustpiped instance named, or rustpiped refuses the key.",
            ),
            AnswerDoc::status(502, "rustpiped cannot be reached."),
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
    FoxdenDoc {
        method: Method::POST,
        path: "/foxden/Users/{userId}/Rustpiped/Options",
        summary: "Sets how many next videos the user's tracked channels give the home Next Up.",
        access: Access::User,
        query: &[],
        body: Some(BodyDoc::Json(foxden_openapi::schema::<OptionsBody>)),
        answers: &[
            AnswerDoc::json(200, "The link.", foxden_openapi::schema::<LinkStatusDto>),
            AnswerDoc::status(400, "A limit past 100."),
            AnswerDoc::status(403, "Another user's, and not an administrator."),
            AnswerDoc::status(404, "No such user, or not linked."),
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
    ApiRoute {
        method: Method::POST,
        path: "/foxden/Users/{userId}/Rustpiped/Options",
        endpoint: |filter| routing::on(filter, save_options),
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
    /// The most next videos the tracked channels give the home screen's
    /// Next Up (ADR 0083); `None` when not linked.
    home_next_up_limit: Option<u32>,
}

/// The user's options for their subscriptions.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
struct OptionsBody {
    /// 0 to 100.
    home_next_up_limit: u32,
}

/// The most `HomeNextUpLimit` may be.
const MAX_HOME_NEXT_UP_LIMIT: u32 = 100;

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

/// Where the addresses in the configured instance's answers may lead;
/// `None` when none is named (or the settings cannot be read, logged).
pub(crate) fn origin(state: &AppState) -> Option<RustpipedOrigin> {
    match load_settings(state) {
        Ok(settings) => RustpipedOrigin::from_address(&settings.address),
        Err(error) => {
            tracing::warn!(%error, "reading {SETTINGS_KEY}.toml");
            None
        }
    }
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
/// credentials, or empty; 400 otherwise. An address with another
/// scheme, host or port than the saved one (or none) unlinks every user
/// first: their keys were made for the old instance, and the next sync
/// would send them to the new one. Their libraries stay, for when they
/// link again.
async fn save_settings(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    body: Result<JsonBody<RustpipedSettings>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let JsonBody(mut settings) = body.map_err(|rejection| rejection.for_parameter("settings"))?;
    settings.address = settings.address.trim().to_owned();
    if !settings.address.is_empty() {
        let key = RustpipedKey::new("check".to_owned());
        if let Err(error) = RustpipedClient::try_new(&state.rustpiped.http, &settings.address, &key)
        {
            return Err(refused("Address", &error.to_string()));
        }
    }
    let previous = rustpiped_settings(&state)?.address;
    let same_instance = match (
        RustpipedOrigin::from_address(&previous),
        RustpipedOrigin::from_address(&settings.address),
    ) {
        (Some(previous), Some(new)) => previous.is_same(&new),
        (None, None) => true,
        _ => false,
    };
    if !same_instance {
        unlink_everyone(&state).await?;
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
    let user = user_checks::self_or_admin(&state, &authorized.auth.info, &user_id).await?;
    let available = !rustpiped_settings(&state)?.address.is_empty();
    let accounts = state.database.rustpiped_accounts();
    let account = accounts.get(user.id).await?;
    let limit = accounts.home_next_up_limit(user.id).await?;
    Ok(Json(status_dto(available, account.as_ref(), limit)).into_response())
}

/// `POST /foxden/Users/{userId}/Rustpiped/Options`, body
/// `{HomeNextUpLimit}`: the link with it saved; 404 when not linked.
async fn save_options(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path(user_id): Path<String>,
    body: Result<JsonBody<OptionsBody>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let user = user_checks::self_or_admin(&state, &authorized.auth.info, &user_id).await?;
    let JsonBody(body) = body.map_err(|rejection| rejection.for_parameter("options"))?;
    if body.home_next_up_limit > MAX_HOME_NEXT_UP_LIMIT {
        return Err(refused("HomeNextUpLimit", "The limit is at most 100."));
    }
    let accounts = state.database.rustpiped_accounts();
    if !accounts
        .set_home_next_up_limit(user.id, body.home_next_up_limit)
        .await?
    {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    }
    let available = !rustpiped_settings(&state)?.address.is_empty();
    let account = accounts.get(user.id).await?;
    let limit = accounts.home_next_up_limit(user.id).await?;
    Ok(Json(status_dto(available, account.as_ref(), limit)).into_response())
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
    let user = user_checks::self_or_admin(&state, &authorized.auth.info, &user_id).await?;
    let JsonBody(body) = body.map_err(|rejection| rejection.for_parameter("link"))?;
    let key = body.api_key.as_deref().map(str::trim).unwrap_or_default();
    if key.is_empty() {
        return Err(refused("ApiKey", "The Renard API key is required."));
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
    let client = RustpipedClient::try_new(&state.rustpiped.http, &address, &key)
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
    // The library fills now rather than at the next scheduled sync;
    // unless a sync of the user's is queued or running already (it reads
    // the new key when its turn comes).
    let user_id = user.id;
    if let Some(sync) = LinkSyncs::begin(&state.rustpiped.link_syncs, user_id) {
        let syncing = state.clone();
        tokio::spawn(async move {
            let _sync = sync;
            if let Err(error) = rustpiped_sync::sync_user(&syncing, user_id).await {
                tracing::warn!(user = %user_id, %error, "the first rustpiped sync failed");
            }
        });
    }
    let account = accounts.get(user.id).await?;
    let limit = accounts.home_next_up_limit(user.id).await?;
    Ok(Json(status_dto(true, account.as_ref(), limit)).into_response())
}

/// `DELETE /foxden/Users/{userId}/Rustpiped` (204): unlinks and deletes the
/// library of subscriptions; 404 when not linked.
async fn unlink(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path(user_id): Path<String>,
) -> Result<Response, ApiError> {
    let user = user_checks::self_or_admin(&state, &authorized.auth.info, &user_id).await?;
    let Some(account) = state.database.rustpiped_accounts().unlink(user.id).await? else {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    };
    state.rustpiped.forget_reads(Some(user.id));
    if let Some(library_id) = account.library_id {
        foxden_library::delete_owned_library(&state.database, library_id)
            .await
            .map_err(|error| ApiError::Internal(error.to_string()))?;
    }
    tracing::info!(user = %user.id, "a user unlinked rustpiped");
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// Removes every user's link (and so their key), keeping their
/// libraries: the instance changed.
async fn unlink_everyone(state: &AppState) -> Result<(), ApiError> {
    let accounts = state.database.rustpiped_accounts();
    let linked = accounts.all().await?;
    for account in &linked {
        accounts.unlink(account.user_id).await?;
    }
    state.rustpiped.forget_reads(None);
    if !linked.is_empty() {
        tracing::info!(
            users = linked.len(),
            "the rustpiped address changed; every user is unlinked"
        );
    }
    Ok(())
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
        path_case: state.config.item_path_case(),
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

fn status_dto(
    available: bool,
    account: Option<&RustpipedAccount>,
    home_next_up_limit: Option<u32>,
) -> LinkStatusDto {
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
        home_next_up_limit,
    }
}

fn refused(field: &str, problem: &str) -> ApiError {
    ApiError::Validation(vec![(field.to_owned(), vec![problem.to_owned()])])
}
