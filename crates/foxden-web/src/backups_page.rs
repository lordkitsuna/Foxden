//! The dashboard's backups (`/web/dashboard/backups`), as jellyfin-web's:
//! a form creating one (the database always; metadata and subtitles when
//! ticked; trickplay is not made here), and every backup, newest first,
//! with its date, server version, path and contents, and Restore asked
//! first (`POST /Backup/Restore`: the server restores at its next start,
//! ADR 0029).

use axum::extract::Query;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use foxden_model::generated::objects::BackupManifestDto;
use foxden_model::generated::objects::BackupOptionsDto;
use foxden_model::generated::objects::BackupRestoreRequestDto;
use leptos::prelude::*;
use serde::Deserialize;

use crate::caller::Caller;
use crate::dashboard_nav::DashboardPage;
use crate::dashboard_page;
use crate::page_error::PageError;
use crate::posted_form::PostedForm;
use crate::translations::Translations;
use crate::user_data_change;
use crate::web_state::WebState;

/// What the page says after a restore was asked for.
#[derive(Debug, Default, Deserialize)]
pub struct BackupsQuery {
    #[serde(default)]
    restoring: Option<String>,
}

/// `GET /web/dashboard/backups`.
pub async fn show(
    State(state): State<WebState>,
    Query(query): Query<BackupsQuery>,
    caller: Caller,
) -> Result<Response, PageError> {
    let shell = dashboard_page::admin_shell(&state.api, &caller).await?;
    let mut backups: Vec<BackupManifestDto> = state.api.get(&caller, "/Backup").await?;
    backups.sort_by(|left, right| {
        right
            .date_created
            .into_datetime()
            .cmp(&left.date_created.into_datetime())
    });
    let text = caller.translations();
    let restoring = query.restoring.is_some();
    let content = move || {
        let notice = restoring.then(|| {
            view! { <p class="settings-hint" role="status">{text.get("MessageRestoreInProgress")}" · "{text.get("MessageWaitingForServer")}</p> }
        });
        let rows = backups
            .into_iter()
            .enumerate()
            .map(|(index, backup)| backup_row(index, backup, text))
            .collect_view();
        view! {
            {notice}
            <p class="settings-hint">{text.get("HeaderBackupsHelp")}</p>
            <form class="settings-form config-form" method="post" action="web/dashboard/backups" data-in-place="">
                <label class="settings-toggle">
                    <input type="checkbox" checked=true disabled=true/>
                    {text.get("LabelDatabase")}
                </label>
                <label class="settings-toggle">
                    <input type="checkbox" name="metadata" value="true"/>
                    {text.get("LabelMetadata")}
                </label>
                <label class="settings-toggle">
                    <input type="checkbox" name="subtitles" value="true"/>
                    {text.get("Subtitles")}
                </label>
                <p class="settings-hint">{text.get("MessageBackupDisclaimer")}</p>
                <button class="button" type="submit">{text.get("ButtonCreateBackup")}</button>
            </form>
            <ul class="user-list">{rows}</ul>
        }
    };
    Ok(dashboard_page::render_page(
        &state,
        &caller,
        shell,
        text.get("HeaderBackups"),
        DashboardPage::Backups,
        content,
    ))
}

/// One backup and its Restore button.
fn backup_row(
    index: usize,
    backup: BackupManifestDto,
    text: Translations,
) -> impl IntoView + use<> {
    let created = backup
        .date_created
        .into_datetime()
        .format("%Y-%m-%d %H:%M")
        .to_string();
    let options = backup.options;
    let contents: Vec<&str> = [
        (options.database, "LabelDatabase"),
        (options.metadata, "LabelMetadata"),
        (options.subtitles, "Subtitles"),
    ]
    .into_iter()
    .filter(|(included, _)| *included)
    .map(|(_, label)| text.get(label))
    .collect();
    let confirm = format!("restore-{index}");
    view! {
        <li class="user-row library-row">
            <span class="user-text">
                <strong>{created}</strong>
                <span class="muted">{format!("{} {}", text.get("LabelVersion"), backup.server_version)}</span>
                <span>{contents.join(", ")}</span>
                <code class="muted">{backup.path.clone()}</code>
            </span>
            <button class="button secondary" type="button" popovertarget=confirm.clone()>{text.get("LabelRestore")}</button>
            <div class="menu confirm" id=confirm popover="auto">
                <p>{text.get("MessageRestoreDisclaimer")}</p>
                <form method="post" action="web/dashboard/backups/restore">
                    <input type="hidden" name="path" value=backup.path/>
                    <button class="button danger" type="submit">{text.get("LabelRestore")}</button>
                </form>
            </div>
        </li>
    }
}

/// `POST /web/dashboard/backups` (`metadata`, `subtitles`).
pub async fn create(
    State(state): State<WebState>,
    caller: Caller,
    headers: HeaderMap,
    body: String,
) -> Result<Response, PageError> {
    if user_data_change::is_cross_site(&headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    dashboard_page::admin_shell(&state.api, &caller).await?;
    let form = PostedForm::parse(&body);
    let options = BackupOptionsDto {
        database: true,
        metadata: form.has("metadata"),
        subtitles: form.has("subtitles"),
        trickplay: false,
    };
    state
        .api
        .post_ignoring_answer(&caller, "/Backup/Create", &options)
        .await?;
    Ok(Redirect::to(&caller.base().web("dashboard/backups")).into_response())
}

/// `POST /web/dashboard/backups/restore` (`path`).
pub async fn restore(
    State(state): State<WebState>,
    caller: Caller,
    headers: HeaderMap,
    body: String,
) -> Result<Response, PageError> {
    if user_data_change::is_cross_site(&headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let Some(path) = PostedForm::parse(&body).text("path") else {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    };
    dashboard_page::admin_shell(&state.api, &caller).await?;
    let request = BackupRestoreRequestDto {
        archive_file_name: path,
    };
    state
        .api
        .post_ignoring_answer(&caller, "/Backup/Restore", &request)
        .await?;
    Ok(Redirect::to(&caller.base().web("dashboard/backups?restoring=1")).into_response())
}
