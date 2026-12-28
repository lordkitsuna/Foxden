//! The user's own sign-in settings (`/web/settings/sign-in`, ADR 0063):
//! each enabled OpenID Connect provider, linked or not, and their links
//! to disabled ones. Linking asks for the current password and signs in
//! there once (the provider comes back to the sign-in callback, which
//! returns here); a link lets the user sign in with that provider as well
//! as with their password. A user an OpenID Connect provider keeps the
//! password of (made at a first sign-in there) has none to give, and gets
//! no link forms. Plain forms, no script.

use axum::Form;
use axum::extract::Path;
use axum::extract::Query;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use leptos::prelude::*;
use serde::Deserialize;
use serde::Serialize;

use crate::api_client::ApiFailure;
use crate::app_shell::AppShell;
use crate::caller::Caller;
use crate::oidc_sign_in_page;
use crate::oidc_sign_in_page::Started;
use crate::page_error::PageError;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::page_shell::Page;
use crate::provider_button::ProviderButton;
use crate::settings_nav::SettingsNav;
use crate::settings_nav::SettingsPage;
use crate::shell_data::Section;
use crate::shell_data::ShellData;
use crate::sign_in_tab;
use crate::translations::Translations;
use crate::web_state::WebState;

/// The page's address below the web root.
const PAGE: &str = "settings/sign-in";

/// One of the user's links, as `/foxden/SignIn/Identities` lists it.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct OwnIdentity {
    provider_id: String,
    provider_name: String,
    subject: String,
    keeps_password: bool,
}

/// The page's query.
#[derive(Debug, Default, Deserialize)]
pub struct SignInSettingsQuery {
    /// The outcome of the last change ([`Outcome::as_query`]).
    done: Option<String>,
}

/// How a change ended, for the page's notice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Linked,
    Unlinked,
    /// The person or the user is linked otherwise.
    Taken,
    /// The provider keeps the user's password.
    Kept,
    WrongPassword,
    Unavailable,
    Refused,
}

impl Outcome {
    const ALL: [Self; 7] = [
        Self::Linked,
        Self::Unlinked,
        Self::Taken,
        Self::Kept,
        Self::WrongPassword,
        Self::Unavailable,
        Self::Refused,
    ];

    fn as_query(self) -> &'static str {
        match self {
            Self::Linked => "linked",
            Self::Unlinked => "unlinked",
            Self::Taken => "taken",
            Self::Kept => "kept",
            Self::WrongPassword => "password",
            Self::Unavailable => "unavailable",
            Self::Refused => "refused",
        }
    }

    fn from_query(query: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|outcome| outcome.as_query() == query)
    }

    fn message_key(self) -> &'static str {
        match self {
            Self::Linked => "FoxdenOwnLinked",
            Self::Unlinked => "FoxdenOwnUnlinked",
            Self::Taken => "FoxdenOwnLinkTaken",
            Self::Kept => "FoxdenOwnUnlinkRefused",
            Self::WrongPassword => "FoxdenOwnLinkPassword",
            Self::Unavailable => "FoxdenSignInUnavailable",
            Self::Refused => "FoxdenSignInRefused",
        }
    }
}

/// `GET /web/settings/sign-in`.
pub async fn show(
    State(state): State<WebState>,
    caller: Caller,
    Query(query): Query<SignInSettingsQuery>,
) -> Result<Response, PageError> {
    let (shell, providers, own) = futures_util::join!(
        ShellData::load(&state.api, &caller),
        state
            .api
            .get::<Vec<ProviderButton>>(&caller, "/foxden/SignIn/Providers"),
        state
            .api
            .get::<Vec<OwnIdentity>>(&caller, "/foxden/SignIn/Identities"),
    );
    let shell = shell?.in_section(Section::Other);
    let spoilers = shell.spoilers;
    let display = shell.display;
    let providers = providers?;
    let mut own = own?;
    let text = caller.translations();
    let title = text.get("Settings");
    let notice = query
        .done
        .as_deref()
        .and_then(Outcome::from_query)
        .map(|outcome| text.get(outcome.message_key()));
    // A user an OpenID Connect provider keeps the password of has none to
    // confirm a link with (the server refuses it): no link forms then.
    let password = if own.iter().any(|identity| {
        identity.keeps_password
            && providers
                .iter()
                .any(|provider| identity.provider_id.eq_ignore_ascii_case(&provider.id))
    }) {
        Password::KeptByProvider
    } else {
        Password::Own
    };
    let mut rows = Vec::new();
    for provider in providers {
        let position = own
            .iter()
            .position(|identity| identity.provider_id.eq_ignore_ascii_case(&provider.id));
        rows.push(match position {
            Some(position) => linked_row(own.swap_remove(position), text).into_any(),
            None => unlinked_row(provider, password, text).into_any(),
        });
    }
    // Links to providers that are disabled now.
    for identity in own {
        rows.push(linked_row(identity, text).into_any());
    }
    let empty = rows.is_empty().then(|| {
        view! { <p class="settings-hint">{text.get("FoxdenNoSignInProviders")}</p> }
    });
    let body = move || {
        view! {
            <AppShell shell=shell>
                <h1 class="page-title">{title}</h1>
                <SettingsNav current=SettingsPage::SignIn/>
                <p class="settings-hint">{text.get("FoxdenOwnSignInHint")}</p>
                {notice.map(|message| view! { <p class="settings-hint" role="status">{message}</p> })}
                {empty}
                <ul class="sign-in-links">{rows}</ul>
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

/// A provider the user is linked to: whom as, and Unlink (unless it keeps
/// their password).
fn linked_row(identity: OwnIdentity, text: Translations) -> impl IntoView + use<> {
    let unlink = (!identity.keeps_password).then(|| {
        let action = format!("web/{PAGE}/{}/unlink", identity.provider_id);
        view! {
            <form method="post" action=action>
                <button class="button secondary" type="submit">{text.get("FoxdenUnlinkOwn")}</button>
            </form>
        }
    });
    view! {
        <li>
            <span>{identity.provider_name}</span>
            <span class="settings-hint">
                {text.get("FoxdenLinked")} " " {text.get("FoxdenSubject")} ": " <code>{identity.subject}</code>
            </span>
            {unlink}
        </li>
    }
}

/// Whether the user has a password of their own to confirm a link with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Password {
    Own,
    /// An OpenID Connect provider keeps it: only an administrator links
    /// another provider.
    KeptByProvider,
}

/// A provider the user is not linked to: Link, with their password (or,
/// without one, who can link it).
fn unlinked_row(
    provider: ProviderButton,
    password: Password,
    text: Translations,
) -> impl IntoView + use<> {
    let link = match password {
        Password::Own => {
            let action = format!("web/{PAGE}/{}/link", provider.id);
            view! {
                // To the provider's page: a navigation of its own.
                <form method="post" action=action data-reload="">
                    <label class="settings-field">
                        {text.get("LabelCurrentPassword")}
                        <input class="text-field" type="password" name="password" autocomplete="current-password"/>
                    </label>
                    <button class="button secondary" type="submit">{text.get("FoxdenLink")}</button>
                </form>
            }
            .into_any()
        }
        Password::KeptByProvider => view! {
            <span class="settings-hint">{text.get("FoxdenOwnLinkNoPassword")}</span>
        }
        .into_any(),
    };
    view! {
        <li>
            <span>{provider.name}</span>
            {link}
        </li>
    }
}

/// A link form as posted.
#[derive(Deserialize)]
pub struct LinkForm {
    #[serde(default)]
    password: String,
}

/// `/foxden/SignIn/Oidc/{providerId}/Link`'s request.
#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct LinkRequest<'a> {
    return_to: String,
    password: &'a str,
}

/// `POST /web/settings/sign-in/{providerId}/link`: to the provider.
pub async fn link(
    State(state): State<WebState>,
    caller: Caller,
    Path(provider_id): Path<String>,
    Form(form): Form<LinkForm>,
) -> Response {
    if !sign_in_tab::is_provider_id(&provider_id) {
        return done(&caller, Outcome::Refused);
    }
    let request = LinkRequest {
        return_to: format!("/web/{PAGE}?done={}", Outcome::Linked.as_query()),
        password: &form.password,
    };
    let path = format!("/foxden/SignIn/Oidc/{provider_id}/Link");
    match state.api.post::<_, Started>(&caller, &path, &request).await {
        Ok(started) => oidc_sign_in_page::to_provider(&caller, &started, true),
        Err(ApiFailure::Status(StatusCode::FORBIDDEN)) => done(&caller, Outcome::WrongPassword),
        Err(failure) => link_failed(&caller, &failure),
    }
}

/// `POST /web/settings/sign-in/{providerId}/unlink`.
pub async fn unlink(
    State(state): State<WebState>,
    caller: Caller,
    Path(provider_id): Path<String>,
) -> Response {
    if !sign_in_tab::is_provider_id(&provider_id) {
        return done(&caller, Outcome::Refused);
    }
    let path = format!("/foxden/SignIn/Oidc/{provider_id}/Link");
    match state.api.delete(&caller, &path).await {
        Ok(()) | Err(ApiFailure::Status(StatusCode::NOT_FOUND)) => done(&caller, Outcome::Unlinked),
        Err(ApiFailure::Status(StatusCode::CONFLICT)) => done(&caller, Outcome::Kept),
        Err(failure) => PageError(failure).into_response(),
    }
}

/// This page saying why a link failed.
pub(crate) fn link_failed(caller: &Caller, failure: &ApiFailure) -> Response {
    let outcome = match failure {
        ApiFailure::Status(StatusCode::CONFLICT) => Outcome::Taken,
        ApiFailure::Status(StatusCode::BAD_GATEWAY) => Outcome::Unavailable,
        _ => Outcome::Refused,
    };
    done(caller, outcome)
}

/// Back to this page, saying how a change ended.
fn done(caller: &Caller, outcome: Outcome) -> Response {
    let page = format!("{PAGE}?done={}", outcome.as_query());
    Redirect::to(&caller.base().web(&page)).into_response()
}
