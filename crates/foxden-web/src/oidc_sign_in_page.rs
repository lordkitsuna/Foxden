//! Signing in through an OpenID Connect provider (ADR 0063): the sign-in
//! page's buttons post to `web/login/oidc/{providerId}`, which sends the
//! browser to the provider and keeps the sign-in's binding secret in an
//! `HttpOnly` cookie; the provider comes back to `web/login/oidc/callback`,
//! which ends the sign-in through `/foxden/SignIn/Oidc/Finish` and stores the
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
use foxden_model::generated::objects::AuthenticationResult;
use serde::Deserialize;
use serde::Serialize;

use crate::api_client::ApiFailure;
use crate::caller;
use crate::caller::Caller;
use crate::caller::OIDC_COOKIE;
use crate::login_page;
use crate::provider_button::ProviderButton;
use crate::sign_in_settings_page;
use crate::sign_in_tab;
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
        .get(caller, "/foxden/SignIn/Providers")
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

/// A sign-in begun (`Start` or `Link`): where to send the browser, and
/// the secret it keeps.
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
pub(crate) struct Started {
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
    if !sign_in_tab::is_provider_id(&provider_id) {
        return login_page::form(&state, &caller, Some("FoxdenSignInRefused"), next).await;
    }
    // An address too long to keep is dropped (home afterwards).
    let next = next.filter(|next| next.len() <= MAX_NEXT);
    let request = StartRequest {
        return_to: next.clone().unwrap_or_default(),
    };
    let path = format!("/foxden/SignIn/Oidc/{provider_id}/Start");
    let started: Started = match state.api.post(&caller, &path, &request).await {
        Ok(started) => started,
        Err(failure) => return failed(&state, &caller, &failure, next).await,
    };
    to_provider(&caller, &started, false)
}

/// The browser sent to the provider, keeping the sign-in's binding (and
/// its device id, which the session made at the end names), and whether
/// it links the signed-in user (`linking`).
pub(crate) fn to_provider(caller: &Caller, started: &Started, linking: bool) -> Response {
    let mut response = Redirect::to(&started.url).into_response();
    let headers = response.headers_mut();
    let cookies = [
        caller::cookie_header(caller, OIDC_COOKIE, &started.binding, PENDING_SECONDS),
        caller::cookie_header(
            caller,
            caller::DEVICE_COOKIE,
            caller.device_id(),
            login_page::COOKIE_SECONDS,
        ),
        caller::cookie_header(
            caller,
            caller::OIDC_LINK_COOKIE,
            if linking { "1" } else { "" },
            if linking { PENDING_SECONDS } else { 0 },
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
    /// A link (no session) rather than a sign-in.
    #[serde(default)]
    linked: bool,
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
        // A link the user gave up at the provider goes back to their
        // sign-in settings, not to a sign-in form for someone signed in.
        let mut response = if caller.is_oidc_linking() {
            sign_in_settings_page::link_failed(
                &caller,
                &ApiFailure::Status(StatusCode::BAD_REQUEST),
            )
        } else {
            login_page::form(&state, &caller, Some("FoxdenSignInRefused"), None).await
        };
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
        .post(&caller, "/foxden/SignIn/Oidc/Finish", &request)
        .await;
    let mut response = match finished {
        Ok(Finished {
            linked: true,
            return_to,
            ..
        }) => Redirect::to(&caller.base().return_to(Some(&return_to))).into_response(),
        Ok(Finished {
            authentication:
                AuthenticationResult {
                    access_token: Some(token),
                    ..
                },
            return_to,
            ..
        }) => login_page::signed_in(&caller, &token, Some(&return_to)),
        Ok(_) => login_page::form(&state, &caller, Some("FoxdenSignInRefused"), None).await,
        // A link of the signed-in user that failed.
        Err(failure) if caller.is_oidc_linking() => {
            sign_in_settings_page::link_failed(&caller, &failure)
        }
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
        ApiFailure::Status(StatusCode::BAD_GATEWAY) => "FoxdenSignInUnavailable",
        _ => "FoxdenSignInRefused",
    };
    login_page::form(state, caller, Some(key), next).await
}

fn forget_binding(caller: &Caller, response: &mut Response) {
    for name in [OIDC_COOKIE, caller::OIDC_LINK_COOKIE] {
        let forgotten = caller::cookie_header(caller, name, "", 0);
        response.headers_mut().append(header::SET_COOKIE, forgotten);
    }
}
