//! "Refresh metadata" (`/web/refresh?id=...&next=...`), as jellyfin-web's
//! `refreshdialog`, for administrators: the mode (scan for new and
//! updated files, search for missing metadata, replace all metadata)
//! and, for the last two, whether to replace images and trickplay
//! images. Each item's refresh is queued (`POST /Items/{id}/Refresh`),
//! then the page returns to `next`. Without script it is a page of its
//! own where jellyfin-web opens a dialog.

use axum::extract::RawQuery;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use leptos::prelude::*;

use crate::api_client::ApiFailure;
use crate::app_shell::AppShell;
use crate::caller::Caller;
use crate::page_error::PageError;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::page_shell::Page;
use crate::posted_form::PostedForm;
use crate::shell_data::Section;
use crate::shell_data::ShellData;
use crate::user_data_change;
use crate::web_state::WebState;

/// How many refresh calls run at once.
const CALLS_AT_ONCE: usize = 8;

/// The dialog's refresh mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// "Scan for new and updated files" (`Default`).
    Scan,
    /// "Search for missing metadata" (`FullRefresh`).
    Missing,
    /// "Replace all metadata" (`FullRefresh`, replacing).
    All,
}

impl Mode {
    fn from_form(value: Option<&str>) -> Option<Self> {
        match value {
            Some("scan") => Some(Self::Scan),
            Some("missing") => Some(Self::Missing),
            Some("all") => Some(Self::All),
            _ => None,
        }
    }
}

/// What a full refresh replaces besides metadata (the dialog's
/// checkboxes).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Replace {
    images: bool,
    trickplay: bool,
}

/// `GET /web/refresh?id=...&next=...`.
pub async fn show(
    State(state): State<WebState>,
    RawQuery(query): RawQuery,
    caller: Caller,
) -> Result<Response, PageError> {
    let form = PostedForm::parse(query.as_deref().unwrap_or_default());
    let Some(ids) = user_data_change::selected_ids(&form).filter(|ids| !ids.is_empty()) else {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    };
    let shell = ShellData::load(&state.api, &caller)
        .await?
        .in_section(Section::Other);
    if !shell.is_administrator {
        return Err(PageError(ApiFailure::Status(StatusCode::FORBIDDEN)));
    }
    let text = caller.translations();
    let ids: Vec<String> = ids.into_iter().map(str::to_owned).collect();
    let first_page = format!("/web/item/{}", ids[0]);
    let next = form.value("next").map(str::to_owned);
    let cancel = caller
        .base()
        .return_to(Some(next.as_deref().unwrap_or(&first_page)));
    let title = text.get("RefreshMetadata");
    let spoilers = shell.spoilers;
    let display = shell.display;
    let body = move || {
        let hidden = ids
            .iter()
            .map(|id| view! { <input type="hidden" name="id" value=id.clone()/> })
            .collect_view();
        view! {
            <AppShell shell=shell>
                <h1 class="page-title">{title}</h1>
                <form class="settings-form" method="post" action="web/refresh">
                    {hidden}
                    {next.map(|next| view! { <input type="hidden" name="next" value=next/> })}
                    <label class="settings-field">
                        {text.get("LabelRefreshMode")}
                        <select name="mode">
                            <option value="scan" selected="">{text.get("ScanForNewAndUpdatedFiles")}</option>
                            <option value="missing">{text.get("SearchForMissingMetadata")}</option>
                            <option value="all">{text.get("ReplaceAllMetadata")}</option>
                        </select>
                    </label>
                    <label class="settings-toggle">
                        <input type="checkbox" name="images" value="true"/>
                        {text.get("ReplaceExistingImages")}
                    </label>
                    <label class="settings-toggle">
                        <input type="checkbox" name="trickplay" value="true"/>
                        {text.get("ReplaceTrickplayImages")}
                    </label>
                    <p class="settings-hint">{text.get("FoxdenRefreshReplaceHint")}</p>
                    <p class="settings-hint">{text.get("RefreshDialogHelp")}</p>
                    <div class="actions">
                        <button class="button" type="submit">{text.get("Refresh")}</button>
                        <a class="button secondary" href=cancel>{text.get("ButtonCancel")}</a>
                    </div>
                </form>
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

/// `POST /web/refresh`: queues each item's refresh, then returns to
/// `next`.
pub async fn refresh(
    State(state): State<WebState>,
    caller: Caller,
    headers: HeaderMap,
    body: String,
) -> Result<Response, PageError> {
    use futures_util::StreamExt;

    if user_data_change::is_cross_site(&headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let form = PostedForm::parse(&body);
    let Some(ids) = user_data_change::selected_ids(&form).filter(|ids| !ids.is_empty()) else {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    };
    let Some(mode) = Mode::from_form(form.value("mode")) else {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    };
    let replace = Replace {
        images: form.has("images"),
        trickplay: form.has("trickplay"),
    };
    let query = refresh_query(mode, replace);
    let paths: Vec<String> = ids
        .iter()
        .map(|id| format!("/Items/{id}/Refresh?{query}"))
        .collect();
    let api = &state.api;
    let caller = &caller;
    let calls = paths
        .into_iter()
        .map(|path| async move { api.post_empty(caller, &path).await });
    let mut results = futures_util::stream::iter(calls).buffer_unordered(CALLS_AT_ONCE);
    while let Some(result) = results.next().await {
        result?;
    }
    Ok(Redirect::to(&caller.base().return_to(form.value("next"))).into_response())
}

/// The refresh call's query, as jellyfin-web's dialog sends it: the
/// replace flags only count for a full refresh.
fn refresh_query(mode: Mode, replace: Replace) -> String {
    let full = mode != Mode::Scan;
    let refresh_mode = if full { "FullRefresh" } else { "Default" };
    format!(
        "MetadataRefreshMode={refresh_mode}&ImageRefreshMode={refresh_mode}\
         &ReplaceAllMetadata={}&ReplaceAllImages={}&RegenerateTrickplay={}",
        mode == Mode::All,
        full && replace.images,
        full && replace.trickplay,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_modes_send_what_jellyfin_web_sends() {
        assert_eq!(
            refresh_query(
                Mode::Scan,
                Replace {
                    images: true,
                    trickplay: true
                }
            ),
            "MetadataRefreshMode=Default&ImageRefreshMode=Default\
             &ReplaceAllMetadata=false&ReplaceAllImages=false&RegenerateTrickplay=false"
        );
        assert_eq!(
            refresh_query(
                Mode::Missing,
                Replace {
                    images: true,
                    trickplay: false
                }
            ),
            "MetadataRefreshMode=FullRefresh&ImageRefreshMode=FullRefresh\
             &ReplaceAllMetadata=false&ReplaceAllImages=true&RegenerateTrickplay=false"
        );
        assert_eq!(
            refresh_query(
                Mode::All,
                Replace {
                    images: false,
                    trickplay: true
                }
            ),
            "MetadataRefreshMode=FullRefresh&ImageRefreshMode=FullRefresh\
             &ReplaceAllMetadata=true&ReplaceAllImages=false&RegenerateTrickplay=true"
        );
    }
}
