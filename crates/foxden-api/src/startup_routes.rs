//! `StartupController` (`Jellyfin.Api/Controllers/StartupController.cs`,
//! `[Authorize(Policy = FirstTimeSetupOrElevated)]`): the startup wizard.

use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing;
use foxden_auth::StartupUserError;
use foxden_model::generated::objects::StartupConfigurationDto;
use foxden_model::generated::objects::StartupRemoteAccessDto;
use foxden_model::generated::objects::StartupUserDto;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::FirstTimeSetupOrElevated;
use crate::JsonBody;
use crate::JsonBodyRejection;
use crate::Negotiation;

type Wizard = Authorized<FirstTimeSetupOrElevated>;

/// The Startup routes.
pub const STARTUP_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::POST,
        path: "/Startup/Complete",
        endpoint: |filter| routing::on(filter, complete),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Startup/Configuration",
        endpoint: |filter| routing::on(filter, get_configuration),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Startup/Configuration",
        endpoint: |filter| routing::on(filter, update_configuration),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Startup/RemoteAccess",
        endpoint: |filter| routing::on(filter, remote_access),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Startup/User",
        endpoint: |filter| routing::on(filter, first_user),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Startup/FirstUser",
        endpoint: |filter| routing::on(filter, first_user),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Startup/User",
        endpoint: |filter| routing::on(filter, update_user),
    },
];

fn save_error(error: impl std::fmt::Display) -> ApiError {
    ApiError::Internal(format!("saving the configuration: {error}"))
}

/// `POST /Startup/Complete`: marks the wizard completed.
async fn complete(_: Wizard, State(state): State<AppState>) -> Result<StatusCode, ApiError> {
    let mut server = (*state.config.server()).clone();
    server.is_startup_wizard_completed = true;
    state.config.save_server(server).map_err(save_error)?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /Startup/Configuration`.
async fn get_configuration(
    _: Wizard,
    State(state): State<AppState>,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let server = state.config.server();
    negotiation.json(&StartupConfigurationDto {
        metadata_country_code: Some(server.metadata_country_code.clone()),
        preferred_metadata_language: Some(server.preferred_metadata_language.clone()),
        server_name: Some(server.server_name.clone()),
        ui_culture: Some(server.ui_culture.clone()),
    })
}

/// `POST /Startup/Configuration`: each value, null as "".
async fn update_configuration(
    _: Wizard,
    State(state): State<AppState>,
    body: Result<JsonBody<StartupConfigurationDto>, JsonBodyRejection>,
) -> Result<StatusCode, ApiError> {
    let JsonBody(dto) =
        body.map_err(|rejection| rejection.for_parameter("startupConfiguration"))?;
    let mut server = (*state.config.server()).clone();
    server.server_name = dto.server_name.unwrap_or_default();
    server.ui_culture = dto.ui_culture.unwrap_or_default();
    server.metadata_country_code = dto.metadata_country_code.unwrap_or_default();
    server.preferred_metadata_language = dto.preferred_metadata_language.unwrap_or_default();
    state.config.save_server(server).map_err(save_error)?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /Startup/RemoteAccess`: sets `EnableRemoteAccess` (the port
/// mapping flag is ignored, as in Jellyfin 10.11).
async fn remote_access(
    _: Wizard,
    State(state): State<AppState>,
    body: Result<JsonBody<StartupRemoteAccessDto>, JsonBodyRejection>,
) -> Result<StatusCode, ApiError> {
    let JsonBody(dto) =
        body.map_err(|rejection| rejection.for_parameter("startupRemoteAccessDto"))?;
    let mut network = (*state.config.network()).clone();
    network.enable_remote_access = dto.enable_remote_access;
    state.config.save_network(network).map_err(save_error)?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /Startup/User` and `/Startup/FirstUser`: the first user's name,
/// creating that user when there is none.
async fn first_user(
    _: Wizard,
    State(state): State<AppState>,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let user =
        foxden_auth::ensure_first_user(&state.database, state.environment.account_name.as_deref())
            .await
            .map_err(|error| ApiError::Internal(format!("first user: {error}")))?;
    negotiation.json(&StartupUserDto {
        name: Some(user.username),
        password: None,
    })
}

/// `POST /Startup/User`: rename the first user and set its password.
async fn update_user(
    _: Wizard,
    State(state): State<AppState>,
    negotiation: Negotiation,
    body: Result<JsonBody<StartupUserDto>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let JsonBody(dto) = body.map_err(|rejection| rejection.for_parameter("startupUserDto"))?;
    match foxden_auth::update_first_user(
        &state.database,
        dto.name.as_deref(),
        dto.password.as_deref(),
    )
    .await
    {
        Ok(()) => Ok(axum::response::IntoResponse::into_response(
            StatusCode::NO_CONTENT,
        )),
        Err(StartupUserError::NoUser) => Err(ApiError::Status(StatusCode::NOT_FOUND)),
        Err(StartupUserError::EmptyPassword) => {
            let mut response = negotiation.string("Password must not be empty")?;
            *response.status_mut() = StatusCode::BAD_REQUEST;
            Ok(response)
        }
        Err(StartupUserError::InvalidName | StartupUserError::NameTaken(_)) => {
            Err(ApiError::Exception(StatusCode::BAD_REQUEST))
        }
        Err(StartupUserError::Database(error)) => {
            Err(ApiError::Internal(format!("startup user: {error}")))
        }
    }
}
