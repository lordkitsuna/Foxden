//! Quick Connect without script: `GET /web/login/quick-connect` asks the
//! server for a code (`/QuickConnect/Initiate`), keeps the secret in an
//! `HttpOnly` cookie and shows the code; the page reloads every 5 s
//! (`Refresh`, as jellyfin-web polls) until the user approves the code on
//! a signed-in device, then signs in (`/Users/AuthenticateWithQuickConnect`)
//! and goes on to `next`.

use axum::extract::Query;
use axum::extract::State;
use axum::http::HeaderValue;
use axum::http::header;
use axum::response::IntoResponse;
use axum::response::Response;
use foxden_model::generated::objects::AuthenticationResult;
use foxden_model::generated::objects::QuickConnectDto;
use foxden_model::generated::objects::QuickConnectResult;
use leptos::prelude::*;

use crate::api_client::ApiFailure;
use crate::asset;
use crate::caller;
use crate::caller::Caller;
use crate::caller::QUICK_CONNECT_COOKIE;
use crate::display_choices::DisplayChoices;
use crate::login_page;
use crate::login_page::LoginQuery;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::page_shell::Page;
use crate::spoiler_protection::SpoilerProtection;
use crate::web_state::WebState;

/// Seconds between checks, and how long a code is waited on.
const POLL_SECONDS: &str = "5";
const PENDING_SECONDS: u32 = 600;

/// `GET /web/login/quick-connect?next=`.
pub async fn show(
    State(state): State<WebState>,
    caller: Caller,
    Query(query): Query<LoginQuery>,
) -> Response {
    let next = query.next;
    let pending = match caller.quick_connect_secret() {
        Some(secret) => {
            let path = format!("/QuickConnect/Connect?Secret={secret}");
            state.api.get::<QuickConnectResult>(&caller, &path).await
        }
        None => state.api.post(&caller, "/QuickConnect/Initiate", &()).await,
    };
    let result = match pending {
        Ok(result) => result,
        Err(_) => {
            let key = if caller.quick_connect_secret().is_some() {
                "QuickConnectDeactivated"
            } else {
                "QuickConnectNotActive"
            };
            let mut response = login_page::form(&state, &caller, Some(key), next).await;
            forget_secret(&caller, &mut response);
            return response;
        }
    };
    if result.authenticated {
        return sign_in(&state, &caller, &result.secret, next.as_deref()).await;
    }
    let mut response = code_page(&state, &caller, &result.code);
    let headers = response.headers_mut();
    headers.insert("refresh", HeaderValue::from_static(POLL_SECONDS));
    headers.append(
        header::SET_COOKIE,
        caller::cookie_header(
            &caller,
            QUICK_CONNECT_COOKIE,
            &result.secret,
            PENDING_SECONDS,
        ),
    );
    headers.append(
        header::SET_COOKIE,
        caller::cookie_header(
            &caller,
            caller::DEVICE_COOKIE,
            caller.device_id(),
            PENDING_SECONDS,
        ),
    );
    response
}

/// Signs in with the approved secret.
async fn sign_in(state: &WebState, caller: &Caller, secret: &str, next: Option<&str>) -> Response {
    let body = QuickConnectDto {
        secret: secret.to_owned(),
    };
    let result: Result<AuthenticationResult, ApiFailure> = state
        .api
        .post(caller, "/Users/AuthenticateWithQuickConnect", &body)
        .await;
    let mut response = match result {
        Ok(AuthenticationResult {
            access_token: Some(token),
            ..
        }) => login_page::signed_in(caller, &token, next),
        _ => {
            login_page::form(
                state,
                caller,
                Some("QuickConnectDeactivated"),
                next.map(str::to_owned),
            )
            .await
        }
    };
    forget_secret(caller, &mut response);
    response
}

fn forget_secret(caller: &Caller, response: &mut Response) {
    response.headers_mut().append(
        header::SET_COOKIE,
        caller::cookie_header(caller, QUICK_CONNECT_COOKIE, "", 0),
    );
}

/// The code to enter on a signed-in device.
fn code_page(state: &WebState, caller: &Caller, code: &str) -> Response {
    let text = caller.translations();
    let prompt = text.format("QuickConnectAuthorizeCode", code);
    let code = code.to_owned();
    let body = move || {
        view! {
            <div class="login-page">
                <div class="login">
                    <span class="brand">
                        <img src=asset::LOGO.href() alt=""/>
                        <span>"Foxden"</span>
                    </span>
                    <h1>{text.get("QuickConnect")}</h1>
                    <p class="quick-connect-code">{code}</p>
                    <p class="quick-connect-prompt">{prompt}</p>
                    <a class="button secondary" href="web/login">{text.get("ButtonSignIn")}</a>
                </div>
            </div>
        }
    };
    let page = Page {
        title: text.get("QuickConnect"),
        caller,
        options: &state.options,
        hydration: Hydration::None,
        spoilers: SpoilerProtection::default(),
        display: DisplayChoices::default(),
    };
    page_shell::render(page, body).into_response()
}
