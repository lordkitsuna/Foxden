//! Linking the user's rustpiped account (`/web/settings/subscriptions`,
//! ADR 0010): an API key made in rustpiped gives the user a
//! Subscriptions library of the channels they follow. Plain forms, no
//! script.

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
use serde::Serialize;
use serde_json::Value;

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
use crate::translations::Translations;
use crate::user_data_change;
use crate::web_state::WebState;

/// The page's address below the web root.
const PAGE: &str = "settings/subscriptions";
/// The longest key accepted.
const MAX_KEY: usize = 512;

/// The user's link, as `/foxden/Users/{userId}/Rustpiped` gives it.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct LinkStatus {
    available: bool,
    linked: bool,
}

/// The caller, as `/Users/Me` gives them.
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct CurrentUser {
    id: String,
}

/// A link to make, as the API takes it.
#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct LinkRequest<'a> {
    api_key: &'a str,
}

/// The page's query.
#[derive(Debug, Default, Deserialize)]
pub struct SubscriptionsQuery {
    /// The outcome of the last change ([`Outcome::as_query`]).
    done: Option<String>,
}

/// How a change ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Linked,
    Unlinked,
    /// rustpiped refused the key, or there was none.
    Refused,
    /// rustpiped could not be asked.
    Unreachable,
}

impl Outcome {
    const ALL: [Self; 4] = [
        Self::Linked,
        Self::Unlinked,
        Self::Refused,
        Self::Unreachable,
    ];

    fn as_query(self) -> &'static str {
        match self {
            Self::Linked => "linked",
            Self::Unlinked => "unlinked",
            Self::Refused => "refused",
            Self::Unreachable => "unreachable",
        }
    }

    fn from_query(query: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|outcome| outcome.as_query() == query)
    }

    fn message_key(self) -> &'static str {
        match self {
            Self::Linked => "FoxdenRustpipedLinked",
            Self::Unlinked => "FoxdenRustpipedUnlinked",
            Self::Refused => "FoxdenRustpipedRefused",
            Self::Unreachable => "FoxdenRustpipedUnreachable",
        }
    }
}

/// `GET /web/settings/subscriptions`.
pub async fn show(
    State(state): State<WebState>,
    caller: Caller,
    Query(query): Query<SubscriptionsQuery>,
) -> Result<Response, PageError> {
    let shell = ShellData::load(&state.api, &caller)
        .await?
        .in_section(Section::Other);
    let path = format!("/foxden/Users/{}/Rustpiped", shell.user_id);
    let status = state.api.get::<LinkStatus>(&caller, &path).await?;
    let spoilers = shell.spoilers;
    let display = shell.display;
    let text = caller.translations();
    let title = text.get("Settings");
    let notice = query
        .done
        .as_deref()
        .and_then(Outcome::from_query)
        .map(|outcome| text.get(outcome.message_key()));
    let content = if status.available {
        forms(&status, text).into_any()
    } else {
        view! { <p class="settings-hint">{text.get("FoxdenRustpipedNotSetUp")}</p> }.into_any()
    };
    let body = move || {
        view! {
            <AppShell shell=shell>
                <h1 class="page-title">{title}</h1>
                <SettingsNav current=SettingsPage::Subscriptions/>
                <p class="settings-hint">{text.get("FoxdenRustpipedIntro")}</p>
                {notice.map(|message| view! { <p class="settings-hint" role="status">{message}</p> })}
                {content}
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

/// The key form, and Unlink once linked.
fn forms(status: &LinkStatus, text: Translations) -> impl IntoView {
    let action = format!("web/{PAGE}");
    let unlink_action = format!("web/{PAGE}/unlink");
    let submit = if status.linked {
        "FoxdenRustpipedReplaceKey"
    } else {
        "FoxdenRustpipedLink"
    };
    let linked = status.linked.then(|| {
        view! {
            <p class="settings-hint">{text.get("FoxdenRustpipedLinked")}</p>
        }
    });
    let unlink = status.linked.then(|| {
        view! {
            <form class="settings-form" method="post" action=unlink_action>
                <p class="settings-hint">{text.get("FoxdenRustpipedUnlinkHint")}</p>
                <button class="button" type="submit">{text.get("FoxdenRustpipedUnlink")}</button>
            </form>
        }
    });
    view! {
        {linked}
        <form class="settings-form" method="post" action=action>
            <label class="settings-field">
                {text.get("FoxdenRustpipedKey")}
                <input class="text-field" type="password" name="key" maxlength=MAX_KEY.to_string() autocomplete="off" required=""/>
            </label>
            <button class="button" type="submit">{text.get(submit)}</button>
        </form>
        {unlink}
    }
}

/// The key form as posted.
#[derive(Deserialize)]
pub struct KeyForm {
    #[serde(default)]
    key: String,
}

/// `POST /web/settings/subscriptions`: links with the key.
pub async fn link(
    State(state): State<WebState>,
    caller: Caller,
    headers: HeaderMap,
    Form(form): Form<KeyForm>,
) -> Response {
    if user_data_change::is_cross_site(&headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let key = form.key.trim();
    if key.is_empty() || key.len() > MAX_KEY {
        return done(&caller, Outcome::Refused);
    }
    let path = match link_path(&state, &caller).await {
        Ok(path) => path,
        Err(failure) => return PageError(failure).into_response(),
    };
    let request = LinkRequest { api_key: key };
    let outcome = match state
        .api
        .post_or_problems::<_, Value>(&caller, &path, &request)
        .await
    {
        Ok(Ok(_)) => Outcome::Linked,
        Ok(Err(_)) => Outcome::Refused,
        Err(ApiFailure::Status(StatusCode::BAD_GATEWAY)) => Outcome::Unreachable,
        Err(failure) => return PageError(failure).into_response(),
    };
    done(&caller, outcome)
}

/// `POST /web/settings/subscriptions/unlink`.
pub async fn unlink(State(state): State<WebState>, caller: Caller, headers: HeaderMap) -> Response {
    if user_data_change::is_cross_site(&headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let path = match link_path(&state, &caller).await {
        Ok(path) => path,
        Err(failure) => return PageError(failure).into_response(),
    };
    match state.api.delete(&caller, &path).await {
        Ok(()) | Err(ApiFailure::Status(StatusCode::NOT_FOUND)) => done(&caller, Outcome::Unlinked),
        Err(failure) => PageError(failure).into_response(),
    }
}

/// The caller's `/foxden/Users/{userId}/Rustpiped`.
async fn link_path(state: &WebState, caller: &Caller) -> Result<String, ApiFailure> {
    let me = state.api.get::<CurrentUser>(caller, "/Users/Me").await?;
    Ok(format!("/foxden/Users/{}/Rustpiped", me.id))
}

/// Back to this page, saying how the change ended.
fn done(caller: &Caller, outcome: Outcome) -> Response {
    let page = format!("{PAGE}?done={}", outcome.as_query());
    Redirect::to(&caller.base().web(&page)).into_response()
}
