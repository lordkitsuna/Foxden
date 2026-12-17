//! The About page (`/web/about`, the user menu) and its block on the
//! dashboard: this server's version and licence, the Jellyfin release it
//! speaks for, and the JPEG XL backend it was built with, with the source
//! offer an AGPL backend asks for (ADR 0008; `GET /foxden/System/About`).

use axum::extract::State;
use axum::response::Response;
use leptos::prelude::*;
use serde::Deserialize;

use crate::api_client::ApiClient;
use crate::api_client::ApiFailure;
use crate::app_shell::AppShell;
use crate::caller::Caller;
use crate::page_error::PageError;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::page_shell::Page;
use crate::shell_data::Section;
use crate::shell_data::ShellData;
use crate::translations::Translations;
use crate::web_state::WebState;

/// The answer of `GET /foxden/System/About`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct AboutFacts {
    pub version: String,
    pub jellyfin_version: String,
    pub licence: String,
    pub source_url: Option<String>,
    pub jpeg_xl: Option<JpegXlFacts>,
}

/// The JPEG XL backend.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct JpegXlFacts {
    pub name: String,
    pub licence: String,
    pub homepage: String,
    pub source_required: bool,
}

impl AboutFacts {
    /// Asks the server.
    pub async fn load(api: &ApiClient, caller: &Caller) -> Result<Self, ApiFailure> {
        api.get(caller, "/foxden/System/About").await
    }
}

/// `GET /web/about`.
pub async fn show(State(state): State<WebState>, caller: Caller) -> Result<Response, PageError> {
    let (shell, facts) = futures_util::join!(
        ShellData::load(&state.api, &caller),
        AboutFacts::load(&state.api, &caller),
    );
    let shell = shell?.in_section(Section::Other);
    let facts = facts?;
    let text = caller.translations();
    let title = text.get("FoxdenAbout");
    let spoilers = shell.spoilers;
    let display = shell.display;
    let body = move || {
        view! {
            <AppShell shell=shell>
                <h1 class="page-title">{title}</h1>
                <AboutBlock facts=facts/>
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

/// The facts, as a list.
#[component]
pub fn AboutBlock(facts: AboutFacts) -> impl IntoView {
    let text = expect_context::<Translations>();
    let jpeg_xl = jpeg_xl_line(facts.jpeg_xl.as_ref(), facts.source_url.as_deref(), text);
    view! {
        <dl class="facts-list">
            <dt>{text.get("LabelServerVersion")}</dt>
            <dd>{format!("Foxden {}", facts.version)}</dd>
            <dt>{text.get("FoxdenCompatibleWith")}</dt>
            <dd>{format!("Jellyfin {}", facts.jellyfin_version)}</dd>
            <dt>{text.get("FoxdenLicence")}</dt>
            <dd>{facts.licence}</dd>
            <dt>{text.get("FoxdenJpegXl")}</dt>
            <dd>{jpeg_xl}</dd>
        </dl>
    }
}

/// The backend, its licence and, when its licence asks for it, where
/// the source is.
fn jpeg_xl_line(
    backend: Option<&JpegXlFacts>,
    source_url: Option<&str>,
    text: Translations,
) -> impl IntoView + use<> {
    let Some(backend) = backend else {
        return view! { <span>{text.get("FoxdenJpegXlNone")}</span> }.into_any();
    };
    let offer = backend.source_required.then(|| match source_url {
        Some(url) => view! {
            <span>" · "<a href=url.to_owned() rel="noopener">{text.get("FoxdenSourceCode")}</a></span>
        }
        .into_any(),
        None => view! { <span>" · "{text.get("FoxdenSourceMissing")}</span> }.into_any(),
    });
    view! {
        <span>
            <a href=backend.homepage.clone() rel="noopener">{backend.name.clone()}</a>
            {format!(" ({})", backend.licence)}
            {offer}
        </span>
    }
    .into_any()
}
