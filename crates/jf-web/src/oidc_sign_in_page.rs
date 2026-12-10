//! Signing in through an OpenID Connect provider (ADR 0063): the sign-in
//! page's buttons post to `web/login/oidc/{providerId}`, which sends the
//! browser to the provider and keeps the sign-in's binding secret in an
//! `HttpOnly` cookie; the provider comes back to `web/login/oidc/callback`,
//! which ends the sign-in through `/rs/SignIn/Oidc/Finish` and stores the
//! token as a password sign-in does. No script needed.

use axum::Form;
use axum::extract::Path;
use axum::extract::Query;
use axum::extract::State;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use jf_model::generated::objects::AuthenticationResult;
use serde::Deserialize;
use serde::Serialize;

use crate::api_client::ApiFailure;
use crate::caller;
use crate::caller::Caller;
use crate::caller::OIDC_COOKIE;
use crate::login_page;
use crate::provider_button::ProviderButton;
use crate::web_state::WebState;

/// How long a sign-in may take at the provider (as the server keeps it).
const PENDING_SECONDS: u32 = 600;
/// The longest `next` the server keeps for a sign-in.
const MAX_NEXT: usize = 2048;
/// How much of a provider's error code is logged.
const MAX_LOGGED_ERROR: usize = 100;

/// The enabled OpenID Connect providers (none when they cannot be read).
pub async fn buttons(state: &WebState, caller: &Caller) -> Vec<ProviderButton> {
    state
        .api
        .get(caller, "/rs/SignIn/Providers")
        .await
        .unwrap_or_default()
}

/// A button's form: where to go afterwards.
#[derive(Debug, Deserialize)]
pub struct StartForm {
    #[serde(default)]
    next: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct StartRequest {
    return_to: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Started {
    url: String,
    binding: String,
}

/// `POST /web/login/oidc/{providerId}`: to the provider.
pub async fn start(
    State(state): State<WebState>,
    caller: Caller,
    Path(provider_id): Path<String>,
    Form(form): Form<StartForm>,
) -> Response {
    let next = form.next;
    if !provider_id
        .chars()
        .all(|character| character.is_ascii_alphanumeric() || character == '-')
    {
        return login_page::form(&state, &caller, Some("RsSignInRefused"), next).await;
    }
    // An address too long to keep is dropped (home afterwards).
    let next = next.filter(|next| next.len() <= MAX_NEXT);
    let request = StartRequest {
        return_to: next.clone().unwrap_or_default(),
    };
    let path = format!("/rs/SignIn/Oidc/{provider_id}/Start");
    let started: Started = match state.api.post(&caller, &path, &request).await {
        Ok(started) => started,
        Err(failure) => return failed(&state, &caller, &failure, next).await,
    };
    let mut response = Redirect::to(&started.url).into_response();
    let headers = response.headers_mut();
    let cookies = [
        caller::cookie_header(
            caller.base(),
            OIDC_COOKIE,
            &started.binding,
            PENDING_SECONDS,
        ),
        // The session made at the end names this browser's device.
        caller::cookie_header(
            caller.base(),
            caller::DEVICE_COOKIE,
            caller.device_id(),
            login_page::COOKIE_SECONDS,
        ),
    ];
    for cookie in cookies {
        headers.append(header::SET_COOKIE, cookie);
    }
    response
}

/// The provider's answer (RFC 6749 4.1.2, RFC 9207).
#[derive(Debug, Deserialize)]
pub struct CallbackQuery {
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    iss: Option<String>,
    #[serde(default)]
    error: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct FinishRequest<'a> {
    state: &'a str,
    code: &'a str,
    iss: Option<&'a str>,
    binding: &'a str,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Finished {
    #[serde(flatten)]
    authentication: AuthenticationResult,
    return_to: String,
}

/// `GET /web/login/oidc/callback`: signed in, or the sign-in page saying
/// why not.
pub async fn callback(
    State(state): State<WebState>,
    caller: Caller,
    Query(query): Query<CallbackQuery>,
) -> Response {
    let (Some(state_value), Some(code), None, Some(binding)) = (
        query.state.as_deref(),
        query.code.as_deref(),
        query.error.as_deref(),
        caller.oidc_binding(),
    ) else {
        if let Some(error) = &query.error {
            // The provider's text: bounded, and quoted by `?`.
            let error: String = error.chars().take(MAX_LOGGED_ERROR).collect();
            tracing::info!(?error, "the provider ended the sign-in");
        }
        let mut response = login_page::form(&state, &caller, Some("RsSignInRefused"), None).await;
        forget_binding(&caller, &mut response);
        return response;
    };
    let request = FinishRequest {
        state: state_value,
        code,
        iss: query.iss.as_deref(),
        binding,
    };
    let finished: Result<Finished, ApiFailure> = state
        .api
        .post(&caller, "/rs/SignIn/Oidc/Finish", &request)
        .await;
    let mut response = match finished {
        Ok(Finished {
            authentication:
                AuthenticationResult {
                    access_token: Some(token),
                    ..
                },
            return_to,
        }) => login_page::signed_in(&caller, &token, Some(&return_to)),
        Ok(_) => login_page::form(&state, &caller, Some("RsSignInRefused"), None).await,
        Err(failure) => failed(&state, &caller, &failure, None).await,
    };
    forget_binding(&caller, &mut response);
    response
}

/// The sign-in page saying why a sign-in failed.
async fn failed(
    state: &WebState,
    caller: &Caller,
    failure: &ApiFailure,
    next: Option<String>,
) -> Response {
    let key = match failure {
        ApiFailure::Status(StatusCode::BAD_GATEWAY) => "RsSignInUnavailable",
        _ => "RsSignInRefused",
    };
    login_page::form(state, caller, Some(key), next).await
}

fn forget_binding(caller: &Caller, response: &mut Response) {
    response.headers_mut().append(
        header::SET_COOKIE,
        caller::cookie_header(caller.base(), OIDC_COOKIE, "", 0),
    );
}
