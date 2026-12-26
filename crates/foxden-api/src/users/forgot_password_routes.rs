//! The forgot-password routes of `UserController` (anonymous): start a
//! reset and redeem its PIN (`PasswordReset`).

use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing;
use chrono::Utc;
use foxden_core::MAX_USERNAME_BYTES;
use foxden_model::generated::objects::ForgotPasswordDto;
use foxden_model::generated::objects::ForgotPasswordPinDto;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::ClientOrigin;
use crate::JsonBody;
use crate::JsonBodyRejection;
use crate::Negotiation;
use crate::users::password_reset::PasswordReset;
use crate::users::password_reset::RequestOrigin;
use crate::users::user_checks;

/// The forgot-password routes.
pub const FORGOT_PASSWORD_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::POST,
        path: "/Users/ForgotPassword",
        endpoint: |filter| routing::on(filter, forgot_password),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Users/ForgotPassword/Pin",
        endpoint: |filter| routing::on(filter, forgot_password_pin),
    },
];

/// `POST /Users/ForgotPassword`: a PIN file for a local request (others
/// are logged), the same answer whatever the name.
///
/// Ours (audit, 2026-12-25): anyone may ask, so an address the login
/// throttle holds back waits here too (429; asking counts as no failure),
/// a name longer than any user's is answered as an unknown one without a
/// lookup, and a remote request is logged at most once a minute per
/// address (Jellyfin logs each).
async fn forgot_password(
    State(state): State<AppState>,
    origin: ClientOrigin,
    negotiation: Negotiation,
    body: Result<JsonBody<ForgotPasswordDto>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let JsonBody(dto) =
        body.map_err(|rejection| rejection.for_parameter("forgotPasswordRequest"))?;
    let address = origin.remote_ip.to_canonical();
    user_checks::check_login_throttle(&state, address)?;
    let request_origin = if origin.is_local_connection || state.is_in_local_network(address) {
        RequestOrigin::LocalNetwork
    } else {
        RequestOrigin::Remote
    };
    // An overlong name is no user's: `start` answers it unread, unlogged.
    let overlong = dto.entered_username.len() > MAX_USERNAME_BYTES;
    if request_origin == RequestOrigin::Remote
        && !overlong
        && state
            .sign_in
            .reset_warnings
            .should_warn(address, Utc::now())
    {
        tracing::warn!(ip = %address, "Password reset process initiated from outside the local network with IP: {address}");
    }
    let reset = PasswordReset::in_folder(&state.environment.paths.data_dir);
    let result = reset
        .start(&state, &dto.entered_username, request_origin)
        .await?;
    negotiation.json(&result)
}

/// `POST /Users/ForgotPassword/Pin`: redeems the PIN (404 when no reset
/// matches). Wrong PINs count against the address as failed logins do
/// (M1 review, C; Jellyfin does not limit them). A PIN is 128 random bits,
/// so guesses spread over many addresses get nowhere either.
async fn forgot_password_pin(
    State(state): State<AppState>,
    origin: ClientOrigin,
    negotiation: Negotiation,
    body: Result<JsonBody<ForgotPasswordPinDto>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let JsonBody(dto) =
        body.map_err(|rejection| rejection.for_parameter("forgotPasswordPinRequest"))?;
    let address = origin.remote_ip.to_canonical();
    let attempt = user_checks::begin_login_attempt(&state, address, None)?;
    let reset = PasswordReset::in_folder(&state.environment.paths.data_dir);
    match reset.redeem(&state, &dto.pin).await {
        Ok(result) => {
            attempt.succeed(Utc::now());
            negotiation.json(&result)
        }
        Err(error) => {
            if matches!(error, ApiError::Exception(StatusCode::NOT_FOUND)) {
                attempt.fail(Utc::now());
            }
            Err(error)
        }
    }
}
