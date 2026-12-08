//! Signing in and out: a plain form (no script needed); the token the
//! API returns is kept in an `HttpOnly` cookie (ADR 0032).

use axum::Form;
use axum::extract::State;
use axum::http::HeaderValue;
use axum::http::header;
use axum::response::Html;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use jf_model::generated::objects::AuthenticateUserByName;
use jf_model::generated::objects::AuthenticationResult;
use leptos::prelude::*;
use serde::Deserialize;

use crate::api_client::ApiFailure;
use crate::caller::Caller;
use crate::caller::DEVICE_COOKIE;
use crate::caller::TOKEN_COOKIE;
use crate::page_error::PageError;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::web_router::BASE_PATH;
use crate::web_state::WebState;

/// Cookies last a year (Jellyfin tokens do not expire).
const COOKIE_SECONDS: u32 = 365 * 24 * 60 * 60;

/// The sign-in form's fields.
#[derive(Debug, Deserialize)]
pub struct SignIn {
    username: String,
    #[serde(default)]
    password: String,
}

/// `GET /rs/web/login`.
pub async fn show(State(state): State<WebState>) -> Html<String> {
    form(&state, None)
}

/// `POST /rs/web/login`: signs in, or shows the form again with the error.
pub async fn submit(
    State(state): State<WebState>,
    caller: Caller,
    Form(sign_in): Form<SignIn>,
) -> Response {
    let body = AuthenticateUserByName {
        username: Some(sign_in.username),
        pw: Some(sign_in.password),
    };
    let result: Result<AuthenticationResult, ApiFailure> = state
        .api
        .post(&caller, "/Users/AuthenticateByName", &body)
        .await;
    let token = match result {
        Ok(AuthenticationResult {
            access_token: Some(token),
            ..
        }) => token,
        Ok(_) | Err(ApiFailure::Unauthorized) => {
            return form(&state, Some("Wrong user name or password.")).into_response();
        }
        Err(failure) => return PageError(failure).into_response(),
    };
    let mut response = Redirect::to(&format!("{BASE_PATH}/")).into_response();
    let cookies = [
        cookie(TOKEN_COOKIE, &token, COOKIE_SECONDS),
        cookie(DEVICE_COOKIE, caller.device_id(), COOKIE_SECONDS),
    ];
    for value in cookies {
        response.headers_mut().append(header::SET_COOKIE, value);
    }
    response
}

/// `POST /rs/web/logout`: ends the session and forgets the token.
pub async fn sign_out(State(state): State<WebState>, caller: Caller) -> Response {
    if caller.token().is_some()
        && let Err(failure) = state.api.post_empty(&caller, "/Sessions/Logout").await
    {
        tracing::debug!("Sign-out: {failure}");
    }
    let mut response = Redirect::to(&format!("{BASE_PATH}/login")).into_response();
    response
        .headers_mut()
        .append(header::SET_COOKIE, cookie(TOKEN_COOKIE, "", 0));
    response
}

/// A `Set-Cookie` value for the web client's path.
fn cookie(name: &str, value: &str, max_age: u32) -> HeaderValue {
    let text =
        format!("{name}={value}; Path={BASE_PATH}; Max-Age={max_age}; HttpOnly; SameSite=Lax");
    HeaderValue::from_str(&text).expect("cookie values are header-safe")
}

/// The sign-in page, with `error` above the form.
fn form(state: &WebState, error: Option<&'static str>) -> Html<String> {
    let body = move || {
        view! {
            <form class="login" method="post" action=format!("{BASE_PATH}/login")>
                <h1>"Sign in"</h1>
                {error.map(|message| view! { <p class="error">{message}</p> })}
                <input name="username" autocomplete="username" placeholder="User name" required=true/>
                <input name="password" type="password" autocomplete="current-password" placeholder="Password"/>
                <button type="submit">"Sign in"</button>
            </form>
        }
    };
    page_shell::render("Sign in", &state.options, Hydration::None, body)
}
