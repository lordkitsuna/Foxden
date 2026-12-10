//! `/rs/SignIn` (ADR 0063, our extension): signing in through OpenID
//! Connect providers, for web clients, all anonymous.
//!
//! 1. `GET /rs/SignIn/Providers`: the enabled OIDC providers (buttons).
//! 2. `POST /rs/SignIn/Oidc/{providerId}/Start` with `ReturnTo` (given
//!    back at the end, for the client to check before following): the
//!    provider's address `Url`, and `Binding`, a secret the client keeps
//!    for the browser (an `HttpOnly` cookie) so the sign-in ends only
//!    there. The provider comes back to the provider's configured
//!    `RedirectUri` (never an address from the request).
//! 3. `POST /rs/SignIn/Oidc/Finish` with the callback's `State`, `Code`
//!    and `Iss`, and the `Binding`: the session, as `AuthenticateByName`
//!    answers it (the authorization header names the client), with
//!    `ReturnTo`.

use std::net::IpAddr;

use axum::extract::Path;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing;
use chrono::Local;
use chrono::Utc;
use jf_auth::LoginContext;
use jf_auth::LoginError;
use jf_auth::OidcCallback;
use jf_auth::OidcError;
use jf_auth::OidcSignInError;
use jf_core::SignInKind;
use jf_model::JfGuid;
use jf_model::generated::objects::AuthenticationResult;
use serde::Deserialize;
use serde::Serialize;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::ClientOrigin;
use crate::JsonBody;
use crate::JsonBodyRejection;
use crate::Negotiation;
use crate::RequestAuth;
use crate::activity_entries::UserChange;
use crate::activity_log;
use crate::client_fields;
use crate::client_fields::ClientFields;
use crate::user_checks;
use crate::user_checks::FailedLogin;

/// The longest `ReturnTo` kept for a sign-in.
const MAX_RETURN_TO: usize = 2048;

/// The OpenID Connect sign-in routes.
pub const OIDC_SIGN_IN_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/rs/SignIn/Providers",
        endpoint: |filter| routing::on(filter, providers),
    },
    ApiRoute {
        method: Method::POST,
        path: "/rs/SignIn/Oidc/{providerId}/Start",
        endpoint: |filter| routing::on(filter, start),
    },
    ApiRoute {
        method: Method::POST,
        path: "/rs/SignIn/Oidc/Finish",
        endpoint: |filter| routing::on(filter, finish),
    },
];

/// A provider to offer a button for.
#[derive(Debug, Serialize)]
#[serde(rename_all = "PascalCase")]
struct ProviderButton {
    id: JfGuid,
    name: String,
}

/// `GET /rs/SignIn/Providers`: the enabled OpenID Connect providers,
/// oldest first.
async fn providers(
    State(state): State<AppState>,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let mut buttons = Vec::new();
    for provider in state.database.sign_in_providers().list().await? {
        if provider.enabled && provider.kind.parse::<SignInKind>() == Ok(SignInKind::Oidc) {
            buttons.push(ProviderButton {
                id: JfGuid::from(provider.id),
                name: provider.name,
            });
        }
    }
    negotiation.json(&buttons)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct StartRequest {
    #[serde(default)]
    return_to: String,
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct StartAnswer {
    url: String,
    binding: String,
}

/// `POST /rs/SignIn/Oidc/{providerId}/Start`: 404 for no enabled OIDC
/// provider of that id, 400 for a `ReturnTo` too long, 429 for an
/// address the login throttle holds back, 502 when the provider cannot
/// be reached.
async fn start(
    State(state): State<AppState>,
    Path(provider_id): Path<String>,
    origin: ClientOrigin,
    negotiation: Negotiation,
    body: Result<JsonBody<StartRequest>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let provider_id = user_checks::route_guid("providerId", &provider_id)?;
    let JsonBody(request) = body.map_err(|rejection| rejection.for_parameter("request"))?;
    let remote_ip = origin.remote_ip.to_canonical();
    user_checks::check_login_throttle(&state, remote_ip)?;
    if request.return_to.len() > MAX_RETURN_TO {
        return Err(ApiError::Status(StatusCode::BAD_REQUEST));
    }
    let started = jf_auth::start_oidc_sign_in(
        &state.database,
        &state.oidc,
        provider_id,
        remote_ip,
        &request.return_to,
    )
    .await
    .map_err(sign_in_error)?;
    let answer = StartAnswer {
        url: started.url,
        binding: started.binding,
    };
    negotiation.json(&answer)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct FinishRequest {
    state: String,
    code: String,
    #[serde(default)]
    iss: Option<String>,
    binding: String,
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct FinishAnswer {
    #[serde(flatten)]
    authentication: AuthenticationResult,
    return_to: String,
}

/// `POST /rs/SignIn/Oidc/Finish`: 401 when the sign-in is unknown,
/// refused or matches no user, 502 when the provider cannot be reached,
/// else as `AuthenticateByName` (disabled, remote access, schedules).
async fn finish(
    State(state): State<AppState>,
    auth: RequestAuth,
    origin: ClientOrigin,
    negotiation: Negotiation,
    body: Result<JsonBody<FinishRequest>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let JsonBody(request) = body.map_err(|rejection| rejection.for_parameter("request"))?;
    let client = ClientFields::of(&auth.info)?;
    let remote_ip = origin.remote_ip.to_canonical();
    user_checks::check_login_throttle(&state, remote_ip)?;
    let context = LoginContext {
        is_local: state.is_in_local_network(remote_ip),
        now: Utc::now(),
        local_now: Local::now().naive_local(),
        new_session: true,
    };
    let callback = OidcCallback {
        state: &request.state,
        code: &request.code,
        issuer: request.iss.as_deref(),
        binding: &request.binding,
    };
    let result =
        jf_auth::finish_oidc_sign_in(&state.database, &state.oidc, callback, context).await;
    let signed_in = match result {
        Ok(signed_in) => signed_in,
        Err(error) => {
            record_refusal(&state, &error, remote_ip).await;
            return Err(sign_in_error(error));
        }
    };
    let user = signed_in.signed_in.user;
    if signed_in.signed_in.created {
        activity_log::log_user_change(&state, UserChange::Created, user.id, &user.username).await;
    }
    let authentication =
        client_fields::start_session(&state, &user, &client, Some(remote_ip)).await?;
    state.login_throttle.record_success(remote_ip);
    let answer = FinishAnswer {
        authentication,
        return_to: signed_in.return_to,
    };
    negotiation.json(&answer)
}

/// A refused sign-in counted by the login throttle and logged as a
/// failed login (`AuthenticationFailed`, with the person as the provider
/// names them).
async fn record_refusal(state: &AppState, error: &OidcSignInError, remote_ip: IpAddr) {
    let person = match error {
        OidcSignInError::Oidc(OidcError::Refused(_)) => "",
        OidcSignInError::NotAllowed(person) | OidcSignInError::NoUser(person) => person.as_str(),
        _ => return,
    };
    state.login_throttle.record_failure(remote_ip, Utc::now());
    let attempt = FailedLogin::Session {
        username: person,
        remote: &remote_ip.to_string(),
    };
    user_checks::log_failed_login(state, &LoginError::InvalidCredentials, attempt).await;
}

/// The status for a failed sign-in (the reason is logged by jf-auth).
fn sign_in_error(error: OidcSignInError) -> ApiError {
    tracing::info!(%error, "OpenID Connect sign-in failed");
    match error {
        OidcSignInError::NoProvider => ApiError::Status(StatusCode::NOT_FOUND),
        OidcSignInError::Oidc(OidcError::Unavailable(_)) => {
            ApiError::Status(StatusCode::BAD_GATEWAY)
        }
        OidcSignInError::Oidc(OidcError::UnknownState | OidcError::Refused(_))
        | OidcSignInError::NotAllowed(_)
        | OidcSignInError::NoUser(_) => ApiError::Exception(StatusCode::UNAUTHORIZED),
        OidcSignInError::Login(error) => user_checks::login_error(error),
    }
}
