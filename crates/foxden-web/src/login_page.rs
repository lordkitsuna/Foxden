//! Signing in and out: a plain form (no script needed); the token the
//! API returns is kept in an `HttpOnly` cookie (ADR 0032).

use axum::Form;
use axum::extract::Query;
use axum::extract::State;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use foxden_model::generated::objects::AuthenticateUserByName;
use foxden_model::generated::objects::AuthenticationResult;
use serde::Deserialize;

use crate::api_client::ApiFailure;
use crate::caller;
use crate::caller::Caller;
use crate::caller::DEVICE_COOKIE;
use crate::caller::TOKEN_COOKIE;
use crate::login_form;
use crate::login_form::LoginForm;
use crate::login_form::QuickConnectOffer;
use crate::oidc_sign_in_page;
use crate::page_error::PageError;
use crate::web_state::WebState;
use crate::wizard_page;

/// Cookies last a year (Jellyfin tokens do not expire).
pub(crate) const COOKIE_SECONDS: u32 = 365 * 24 * 60 * 60;

/// The sign-in form's fields.
#[derive(Debug, Deserialize)]
pub struct SignIn {
    username: String,
    #[serde(default)]
    password: String,
    #[serde(default)]
    next: Option<String>,
}

/// The sign-in page's query: where to go afterwards.
#[derive(Debug, Default, Deserialize)]
pub struct LoginQuery {
    #[serde(default)]
    pub next: Option<String>,
}

/// `GET /web/login?next=`; the startup wizard while the server is not
/// set up yet.
pub async fn show(
    State(state): State<WebState>,
    caller: Caller,
    Query(query): Query<LoginQuery>,
) -> Response {
    if matches!(
        wizard_page::is_completed(&state.api, &caller).await,
        Ok(false)
    ) {
        return Redirect::to(&caller.base().web("wizard/start")).into_response();
    }
    form(&state, &caller, None, query.next).await
}

/// `POST /web/login`: signs in, or shows the form again with the error.
pub async fn submit(
    State(state): State<WebState>,
    caller: Caller,
    Form(sign_in): Form<SignIn>,
) -> Response {
    let next = sign_in.next;
    let body = AuthenticateUserByName {
        username: Some(sign_in.username),
        pw: Some(sign_in.password),
    };
    let result: Result<AuthenticationResult, ApiFailure> = state
        .api
        .post(&caller, "/Users/AuthenticateByName", &body)
        .await;
    match result {
        Ok(AuthenticationResult {
            access_token: Some(token),
            ..
        }) => signed_in(&caller, &token, next.as_deref()),
        // An empty name is a 400 (a form sent without the browser's
        // `required` check).
        Ok(_) | Err(ApiFailure::Unauthorized | ApiFailure::Status(StatusCode::BAD_REQUEST)) => {
            form(&state, &caller, Some("MessageInvalidUser"), next).await
        }
        // The login throttle (too many failed sign-ins from here).
        Err(ApiFailure::Status(StatusCode::TOO_MANY_REQUESTS)) => {
            form(&state, &caller, Some("FoxdenTooManyAttempts"), next).await
        }
        Err(failure) => PageError(failure).into_response(),
    }
}

/// The redirect to `next` that stores the token and device id.
pub fn signed_in(caller: &Caller, token: &str, next: Option<&str>) -> Response {
    let mut response = Redirect::to(&caller.base().return_to(next)).into_response();
    let cookies = [
        caller::cookie_header(caller, TOKEN_COOKIE, token, COOKIE_SECONDS),
        caller::cookie_header(caller, DEVICE_COOKIE, caller.device_id(), COOKIE_SECONDS),
        // A guest signing in is a guest no more (P21.5).
        caller::cookie_header(caller, caller::GUEST_COOKIE, "", 0),
    ];
    for value in cookies {
        response.headers_mut().append(header::SET_COOKIE, value);
    }
    response
}

/// The sign-in page with the string `error_key` above the form; Quick
/// Connect is offered when the server has it on.
pub async fn form(
    state: &WebState,
    caller: &Caller,
    error_key: Option<&'static str>,
    next: Option<String>,
) -> Response {
    let enabled: Result<bool, ApiFailure> = state.api.get(caller, "/QuickConnect/Enabled").await;
    let quick_connect = if matches!(enabled, Ok(true)) {
        QuickConnectOffer::Offered
    } else {
        QuickConnectOffer::NotOffered
    };
    let login = LoginForm {
        error_key,
        next: next.unwrap_or_default(),
        quick_connect,
        providers: oidc_sign_in_page::buttons(state, caller).await,
    };
    login_form::render(state, caller, login)
}

/// `POST /web/logout`: ends the session and forgets the token.
pub async fn sign_out(State(state): State<WebState>, caller: Caller) -> Response {
    if caller.token().is_some()
        && let Err(failure) = state.api.post_empty(&caller, "/Sessions/Logout").await
    {
        tracing::debug!("Sign-out: {failure}");
    }
    let mut response = Redirect::to(&caller.base().web("login")).into_response();
    for name in [TOKEN_COOKIE, caller::GUEST_COOKIE] {
        response.headers_mut().append(
            header::SET_COOKIE,
            caller::cookie_header(&caller, name, "", 0),
        );
    }
    response
}
