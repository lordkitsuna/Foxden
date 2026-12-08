//! Signing in and out: a plain form (no script needed); the token the
//! API returns is kept in an `HttpOnly` cookie (ADR 0032).

use axum::Form;
use axum::extract::State;
use axum::http::HeaderValue;
use axum::http::header;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use jf_model::generated::objects::AuthenticateUserByName;
use jf_model::generated::objects::AuthenticationResult;
use leptos::prelude::*;
use serde::Deserialize;

use crate::api_client::ApiFailure;
use crate::asset;
use crate::base_path::BasePath;
use crate::caller::Caller;
use crate::caller::DEVICE_COOKIE;
use crate::caller::TOKEN_COOKIE;
use crate::page_error::PageError;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::page_shell::Page;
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

/// `GET /web/login`.
pub async fn show(State(state): State<WebState>, caller: Caller) -> Response {
    form(&state, &caller, None)
}

/// `POST /web/login`: signs in, or shows the form again with the error.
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
            return form(&state, &caller, Some("MessageInvalidUser"));
        }
        Err(failure) => return PageError(failure).into_response(),
    };
    let mut response = Redirect::to(&caller.base().web("")).into_response();
    let cookies = [
        cookie(caller.base(), TOKEN_COOKIE, &token, COOKIE_SECONDS),
        cookie(
            caller.base(),
            DEVICE_COOKIE,
            caller.device_id(),
            COOKIE_SECONDS,
        ),
    ];
    for value in cookies {
        response.headers_mut().append(header::SET_COOKIE, value);
    }
    response
}

/// `POST /web/logout`: ends the session and forgets the token.
pub async fn sign_out(State(state): State<WebState>, caller: Caller) -> Response {
    if caller.token().is_some()
        && let Err(failure) = state.api.post_empty(&caller, "/Sessions/Logout").await
    {
        tracing::debug!("Sign-out: {failure}");
    }
    let mut response = Redirect::to(&caller.base().web("login")).into_response();
    response.headers_mut().append(
        header::SET_COOKIE,
        cookie(caller.base(), TOKEN_COOKIE, "", 0),
    );
    response
}

/// A `Set-Cookie` value for the web client's path.
fn cookie(base: &BasePath, name: &str, value: &str, max_age: u32) -> HeaderValue {
    let path = base.web("");
    let path = path.trim_end_matches('/');
    let text = format!("{name}={value}; Path={path}; Max-Age={max_age}; HttpOnly; SameSite=Lax");
    HeaderValue::from_str(&text).expect("cookie values are header-safe")
}

/// The sign-in page, with the string `error_key` above the form.
fn form(state: &WebState, caller: &Caller, error_key: Option<&'static str>) -> Response {
    let text = caller.translations();
    let error = error_key.map(|key| text.get(key));
    let body = move || {
        view! {
            <div class="login-page">
                <form class="login" method="post" action="web/login">
                    <span class="brand">
                        <img src=asset::LOGO.href() alt=""/>
                        <span>"Jellyfin RS"</span>
                    </span>
                    <h1>{text.get("ButtonSignIn")}</h1>
                    {error.map(|message| view! { <p class="error">{message}</p> })}
                    <label class="field">
                        {text.get("LabelUser")}
                        <input name="username" autocomplete="username" required=true/>
                    </label>
                    <label class="field">
                        {text.get("LabelPassword")}
                        <input name="password" type="password" autocomplete="current-password"/>
                    </label>
                    <button class="button" type="submit">{text.get("ButtonSignIn")}</button>
                </form>
            </div>
        }
    };
    let page = Page {
        title: text.get("ButtonSignIn"),
        caller,
        options: &state.options,
        hydration: Hydration::None,
    };
    page_shell::render(page, body)
}
