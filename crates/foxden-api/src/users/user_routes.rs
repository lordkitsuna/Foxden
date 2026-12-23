//! `UserController` (`Jellyfin.Api/Controllers/UserController.cs`): logging
//! in. Managing users: `user_admin_routes`, `user_update_routes`.

use axum::extract::Path;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing;
use chrono::Local;
use chrono::Utc;
use foxden_auth::LoginContext;
use foxden_model::generated::objects::AuthenticateUserByName;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::ClientFields;
use crate::ClientOrigin;
use crate::JsonBody;
use crate::JsonBodyRejection;
use crate::Negotiation;
use crate::QueryParams;
use crate::RequestAuth;
use crate::events::activity_entries::UserChange;
use crate::events::activity_log;
use crate::users::client_fields;
use crate::users::user_checks;
use crate::users::user_checks::FailedLogin;

/// The login route.
pub const USER_ROUTES: &[ApiRoute] = &[ApiRoute {
    method: Method::POST,
    path: "/Users/AuthenticateByName",
    endpoint: |filter| routing::on(filter, authenticate_by_name),
}];

/// `POST /Users/{userId}/Authenticate`: obsolete and left out of the spec
/// (`ApiExplorerSettings(IgnoreApi = true)`), still served.
pub const HIDDEN_USER_ROUTES: &[ApiRoute] = &[ApiRoute {
    method: Method::POST,
    path: "/Users/{userId}/Authenticate",
    endpoint: |filter| routing::on(filter, authenticate_by_id),
}];

/// `POST /Users/AuthenticateByName` (anonymous).
async fn authenticate_by_name(
    State(state): State<AppState>,
    auth: RequestAuth,
    origin: ClientOrigin,
    negotiation: Negotiation,
    body: Result<JsonBody<AuthenticateUserByName>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let JsonBody(request) = body.map_err(|rejection| rejection.for_parameter("request"))?;
    let login = Login {
        username: request.username.as_deref().unwrap_or_default(),
        password: request.pw.as_deref().unwrap_or_default(),
    };
    open_session(&state, &auth, &origin, &negotiation, login).await
}

/// `POST /Users/{userId}/Authenticate?pw=` (anonymous, obsolete): the
/// user's name with `pw`; an unknown user is 404 "User not found".
async fn authenticate_by_id(
    State(state): State<AppState>,
    Path(user_id): Path<String>,
    auth: RequestAuth,
    origin: ClientOrigin,
    negotiation: Negotiation,
    query: QueryParams,
) -> Result<Response, ApiError> {
    let user_id = user_checks::route_guid("userId", &user_id)?;
    let password = query.required("pw")?.to_owned();
    let Some(user) = user_checks::find_user(&state, user_id).await? else {
        return user_checks::status_text(&negotiation, StatusCode::NOT_FOUND, "User not found");
    };
    let login = Login {
        username: &user.username,
        password: &password,
    };
    open_session(&state, &auth, &origin, &negotiation, login).await
}

/// A name and password to log in with.
struct Login<'a> {
    username: &'a str,
    password: &'a str,
}

/// Checks the password, then opens a session as
/// `SessionManager.AuthenticateNewSession` does.
async fn open_session(
    state: &AppState,
    auth: &RequestAuth,
    origin: &ClientOrigin,
    negotiation: &Negotiation,
    login: Login<'_>,
) -> Result<Response, ApiError> {
    let client = ClientFields::of(&auth.info)?;
    let remote_ip = origin.remote_ip.to_canonical();
    let context = LoginContext {
        is_local: state.is_in_local_network(remote_ip),
        now: Utc::now(),
        local_now: Local::now().naive_local(),
        new_session: true,
    };
    user_checks::begin_login_attempt(state, remote_ip, Some(login.username))?;
    let result =
        foxden_auth::sign_in_by_name(&state.database, login.username, login.password, context)
            .await;
    if let Ok(signed_in) = &result
        && signed_in.created
    {
        // A directory's person, made at their first sign-in (ADR 0063).
        let user = &signed_in.user;
        activity_log::log_user_change(state, UserChange::Created, user.id, &user.username).await;
    }
    let result = result.map(|signed_in| signed_in.user);
    user_checks::record_login_result(state, remote_ip, Some(login.username), &result);
    if let Err(error) = &result {
        let attempt = FailedLogin::Session {
            username: login.username,
            remote: &remote_ip.to_string(),
        };
        user_checks::log_failed_login(state, error, attempt).await;
    }
    let user = result.map_err(user_checks::login_error)?;
    let result = client_fields::start_session(state, &user, &client, Some(remote_ip)).await?;
    negotiation.json(&result)
}
