//! Approving a Quick Connect code (`/web/settings/quick-connect`): another
//! app shows a code, the signed-in user enters it here, and that app is
//! signed in as them. The way into other apps for people who sign in only
//! through OpenID Connect (ADR 0063). Plain form, no script.

use axum::Form;
use axum::extract::Query;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use leptos::prelude::*;
use serde::Deserialize;

use crate::api_client::ApiFailure;
use crate::app_shell::AppShell;
use crate::caller::Caller;
use crate::page_error::PageError;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::page_shell::Page;
use crate::settings_nav::SettingsNav;
use crate::settings_nav::SettingsPage;
use crate::shell_data::Section;
use crate::shell_data::ShellData;
use crate::web_state::WebState;

/// The page's address below the web root.
const PAGE: &str = "settings/quick-connect";
/// The longest code accepted (Jellyfin's are six digits).
const MAX_CODE: usize = 32;

/// The page's query.
#[derive(Debug, Default, Deserialize)]
pub struct QuickConnectQuery {
    /// The outcome of the last code ([`Outcome::as_query`]).
    done: Option<String>,
}

/// How approving a code ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Approved,
    /// No such code waiting.
    Unknown,
    /// The code was approved already.
    AlreadyApproved,
    /// Not a code at all.
    Invalid,
    /// Quick Connect is off on this server.
    Disabled,
}

impl Outcome {
    const ALL: [Self; 5] = [
        Self::Approved,
        Self::Unknown,
        Self::AlreadyApproved,
        Self::Invalid,
        Self::Disabled,
    ];

    fn as_query(self) -> &'static str {
        match self {
            Self::Approved => "approved",
            Self::Unknown => "unknown",
            Self::AlreadyApproved => "already",
            Self::Invalid => "invalid",
            Self::Disabled => "disabled",
        }
    }

    fn from_query(query: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|outcome| outcome.as_query() == query)
    }

    fn message_key(self) -> &'static str {
        match self {
            Self::Approved => "QuickConnectAuthorizeSuccess",
            Self::Unknown => "QuickConnectAuthorizeFail",
            Self::AlreadyApproved => "FoxdenQuickConnectAlreadyApproved",
            Self::Invalid => "QuickConnectInvalidCode",
            Self::Disabled => "QuickConnectNotActive",
        }
    }
}

/// `GET /web/settings/quick-connect`.
pub async fn show(
    State(state): State<WebState>,
    caller: Caller,
    Query(query): Query<QuickConnectQuery>,
) -> Result<Response, PageError> {
    let (shell, enabled) = futures_util::join!(
        ShellData::load(&state.api, &caller),
        state.api.get::<bool>(&caller, "/QuickConnect/Enabled"),
    );
    let shell = shell?.in_section(Section::Other);
    let enabled = enabled?;
    let spoilers = shell.spoilers;
    let display = shell.display;
    let text = caller.translations();
    let title = text.get("Settings");
    let notice = query
        .done
        .as_deref()
        .and_then(Outcome::from_query)
        .or((!enabled).then_some(Outcome::Disabled))
        .map(|outcome| text.get(outcome.message_key()));
    let action = format!("web/{PAGE}");
    let form = enabled.then(|| {
        view! {
            <form class="settings-form" method="post" action=action>
                <label class="settings-field">
                    {text.get("LabelQuickConnectCode")}
                    <input class="text-field" type="text" name="code" inputmode="numeric" maxlength=MAX_CODE.to_string() autocomplete="off" required=""/>
                </label>
                <button class="button" type="submit">{text.get("Authorize")}</button>
            </form>
        }
    });
    let body = move || {
        view! {
            <AppShell shell=shell>
                <h1 class="page-title">{title}</h1>
                <SettingsNav current=SettingsPage::QuickConnect/>
                <p class="settings-hint">{text.get("QuickConnectDescription")}</p>
                {notice.map(|message| view! { <p class="settings-hint" role="status">{message}</p> })}
                {form}
            </AppShell>
        }
    };
    let page = Page {
        title,
        caller: &caller,
        options: &state.options,
        hydration: Hydration::None,
        spoilers,
        display,
    };
    Ok(page_shell::render(page, body))
}

/// The code form as posted.
#[derive(Deserialize)]
pub struct CodeForm {
    #[serde(default)]
    code: String,
}

/// `POST /web/settings/quick-connect`: approves the code for the caller.
pub async fn approve(
    State(state): State<WebState>,
    caller: Caller,
    headers: HeaderMap,
    Form(form): Form<CodeForm>,
) -> Response {
    if !is_same_origin(&headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let code = form.code.trim();
    if code.is_empty()
        || code.len() > MAX_CODE
        || !code.bytes().all(|byte| byte.is_ascii_alphanumeric())
    {
        return done(&caller, Outcome::Invalid);
    }
    // Asked first: the API's "disabled" is a 401, as an expired token is.
    match state
        .api
        .get::<bool>(&caller, "/QuickConnect/Enabled")
        .await
    {
        Ok(true) => {}
        Ok(false) => return done(&caller, Outcome::Disabled),
        Err(failure) => return PageError(failure).into_response(),
    }
    let path = format!("/QuickConnect/Authorize?code={code}");
    let outcome = match state.api.post_empty(&caller, &path).await {
        Ok(()) => Outcome::Approved,
        Err(ApiFailure::Status(StatusCode::NOT_FOUND)) => Outcome::Unknown,
        Err(ApiFailure::Status(StatusCode::CONFLICT)) => Outcome::AlreadyApproved,
        Err(failure) => return PageError(failure).into_response(),
    };
    done(&caller, outcome)
}

/// Whether the form came from this server's own pages. Stricter than
/// `page_guard`, which also lets through `none` (a request the user
/// started outside any page): approving an attacker's code would give
/// their device a session, so only a post from the page itself counts.
/// No `Sec-Fetch-Site` (an older browser) is let through, as elsewhere.
fn is_same_origin(headers: &HeaderMap) -> bool {
    headers
        .get("sec-fetch-site")
        .is_none_or(|site| site.as_bytes() == b"same-origin")
}

/// Back to this page, saying how the code ended.
fn done(caller: &Caller, outcome: Outcome) -> Response {
    let page = format!("{PAGE}?done={}", outcome.as_query());
    Redirect::to(&caller.base().web(&page)).into_response()
}
