//! `QuickConnectController` and `UserController.AuthenticateWithQuickConnect`:
//! a signed-in user authorizes a code shown on another device, which then
//! logs in with its secret.

use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing;
use chrono::Utc;
use foxden_core::PermissionKind;
use foxden_db::UserDetails;
use foxden_model::JfGuid;
use foxden_model::generated::objects::QuickConnectDto;
use uuid::Uuid;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::ClientFields;
use crate::ClientOrigin;
use crate::DefaultPolicy;
use crate::JsonBody;
use crate::JsonBodyRejection;
use crate::Negotiation;
use crate::QueryParams;
use crate::QuickConnectError;
use crate::RequestAuth;
use crate::users::client_fields;
use crate::users::user_checks;

/// The QuickConnect routes.
pub const QUICK_CONNECT_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/QuickConnect/Enabled",
        endpoint: |filter| routing::on(filter, enabled),
    },
    ApiRoute {
        method: Method::POST,
        path: "/QuickConnect/Initiate",
        endpoint: |filter| routing::on(filter, initiate),
    },
    ApiRoute {
        method: Method::GET,
        path: "/QuickConnect/Connect",
        endpoint: |filter| routing::on(filter, connect),
    },
    ApiRoute {
        method: Method::POST,
        path: "/QuickConnect/Authorize",
        endpoint: |filter| routing::on(filter, authorize),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Users/AuthenticateWithQuickConnect",
        endpoint: |filter| routing::on(filter, authenticate),
    },
];

/// `GET /QuickConnect/Initiate` (obsolete, left out of the spec).
pub const HIDDEN_QUICK_CONNECT_ROUTES: &[ApiRoute] = &[ApiRoute {
    method: Method::GET,
    path: "/QuickConnect/Initiate",
    endpoint: |filter| routing::on(filter, initiate),
}];

fn enabled_flag(state: &AppState) -> bool {
    state.config.server().quick_connect_available
}

/// The controllers' `Unauthorized("Quick connect is disabled")`.
fn disabled(negotiation: &Negotiation) -> Result<Response, ApiError> {
    user_checks::status_text(
        negotiation,
        StatusCode::UNAUTHORIZED,
        "Quick connect is disabled",
    )
}

fn quick_connect_error(error: &QuickConnectError) -> ApiError {
    match error {
        QuickConnectError::NotFound => ApiError::Exception(StatusCode::NOT_FOUND),
        // Jellyfin: `InvalidOperationException`, a 500 (M1 review, J).
        QuickConnectError::AlreadyAuthorized => ApiError::Exception(StatusCode::CONFLICT),
        QuickConnectError::Busy => ApiError::Exception(StatusCode::SERVICE_UNAVAILABLE),
        QuickConnectError::WrongCodes {
            retry_after_seconds,
        } => ApiError::TooManyRequests {
            retry_after_seconds: *retry_after_seconds,
        },
    }
}

/// `GET /QuickConnect/Enabled` (anonymous): `QuickConnectAvailable`.
async fn enabled(
    State(state): State<AppState>,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    negotiation.json(&enabled_flag(&state))
}

/// `POST /QuickConnect/Initiate` (anonymous): a request for the calling
/// client (its four fields are required, 400, checked before the enabled
/// flag). Ours: a client address has a few requests waiting at most
/// (503 past them, as when the server has too many).
async fn initiate(
    State(state): State<AppState>,
    auth: RequestAuth,
    origin: ClientOrigin,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let client = ClientFields::of(&auth.info)?;
    if !enabled_flag(&state) {
        return disabled(&negotiation);
    }
    let address = origin.remote_ip.to_canonical();
    let request = state
        .sign_in
        .quick_connect
        .initiate(&client, address, Utc::now())
        .map_err(|error| quick_connect_error(&error))?;
    negotiation.json(&request)
}

/// `GET /QuickConnect/Connect?secret=` (anonymous): the request's state;
/// unknown → 404 "Unknown secret".
async fn connect(
    State(state): State<AppState>,
    negotiation: Negotiation,
    query: QueryParams,
) -> Result<Response, ApiError> {
    let secret = query.required("secret")?;
    if !enabled_flag(&state) {
        return disabled(&negotiation);
    }
    match state.sign_in.quick_connect.status(secret, Utc::now()) {
        Ok(request) => negotiation.json(&request),
        Err(_) => user_checks::status_text(&negotiation, StatusCode::NOT_FOUND, "Unknown secret"),
    }
}

/// `POST /QuickConnect/Authorize?code=&userId=` (`[Authorize]`): logs the
/// requesting device in as the user (another user than the caller needs an
/// administrator) through `AuthenticateDirect` — no password, remote-access
/// or schedule check, but a disabled user is refused (403) and device
/// access and the session limit apply.
///
/// Ours (outside review, 2026-12-24): a wrong code is a failed login of
/// the caller's address and account, and the server takes few a minute
/// from anyone (`QuickConnect::begin_authorize`), so six digits cannot be
/// guessed to pair someone's device with the guesser's account.
async fn authorize(
    _: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    auth: RequestAuth,
    origin: ClientOrigin,
    negotiation: Negotiation,
    query: QueryParams,
) -> Result<Response, ApiError> {
    let code = query.required("code")?.to_owned();
    let named = query.optional::<JfGuid>("userId")?.map(JfGuid::into_uuid);
    let principal = auth
        .principal()
        .ok_or(ApiError::Bare(StatusCode::UNAUTHORIZED))?;
    let user_id = user_checks::request_user_id(principal, named)?;
    if !enabled_flag(&state) {
        return disabled(&negotiation);
    }
    let caller = principal.user.as_ref().map(|user| user.username.as_str());
    let address = origin.remote_ip.to_canonical();
    let attempt = user_checks::begin_login_attempt(&state, address, caller)?;
    let now = Utc::now();
    let request = match state.sign_in.quick_connect.begin_authorize(&code, now) {
        Ok(request) => request,
        Err(error) => {
            if error == QuickConnectError::NotFound {
                attempt.fail(now);
            }
            return Err(quick_connect_error(&error));
        }
    };
    // The code was right: the check ends without a verdict on a password.
    drop(attempt);
    let user = direct_user(&state, user_id).await?;
    // Jellyfin's `AuthenticateDirect` skips this; the token would be refused
    // anyway, so say so now (M1 review, G).
    if user.has_permission(PermissionKind::IsDisabled) {
        return Err(ApiError::Exception(StatusCode::FORBIDDEN));
    }
    let client = ClientFields {
        app: request.app_name.clone(),
        app_version: request.app_version.clone(),
        device_id: request.device_id.clone(),
        device_name: request.device_name.clone(),
    };
    let result = client_fields::start_session(&state, &user, &client, None).await?;
    state
        .sign_in
        .quick_connect
        .complete_authorize(&request, result, now);
    negotiation.json(&true)
}

/// `AuthenticateDirect`'s user: by id, else by the (absent) name, which is
/// `ArgumentException` (400).
async fn direct_user(state: &AppState, user_id: Uuid) -> Result<UserDetails, ApiError> {
    if user_id.is_nil() {
        return Err(ApiError::Exception(StatusCode::BAD_REQUEST));
    }
    user_checks::find_user(state, user_id)
        .await?
        .ok_or(ApiError::Exception(StatusCode::BAD_REQUEST))
}

/// `POST /Users/AuthenticateWithQuickConnect` (anonymous, body `request`):
/// the login an authorized secret holds (the same token each time until it
/// expires). Disabled → `AuthenticationException` 401; unknown → 404.
async fn authenticate(
    State(state): State<AppState>,
    negotiation: Negotiation,
    body: Result<JsonBody<QuickConnectDto>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let JsonBody(request) = body.map_err(|rejection| rejection.for_parameter("request"))?;
    if !enabled_flag(&state) {
        return Err(ApiError::Exception(StatusCode::UNAUTHORIZED));
    }
    let result = state
        .sign_in
        .quick_connect
        .authorized(&request.secret, Utc::now())
        .map_err(|error| quick_connect_error(&error))?;
    negotiation.json(&result)
}
