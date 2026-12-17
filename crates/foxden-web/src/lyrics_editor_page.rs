//! The lyrics editor (`/web/item/{id}/lyrics`), for administrators, as
//! jellyfin-web's `lyricseditor` (`canEditLyrics`): the track's lyrics
//! (`GET /Audio/{id}/Lyrics`), deleting them, uploading a `.lrc` or
//! `.txt` file, and searching the lyrics providers (LRCLIB where the
//! library enabled it, ADR 0067) with a preview of each result and a
//! button downloading it. Every change needs `EnableLyricManagement`,
//! administrators included, which the user DTO never reports (Jellyfin's
//! `GetUserDto` leaves it false): as in jellyfin-web the forms show, and
//! a change the API forbids comes back saying the permission is needed.

use axum::extract::Multipart;
use axum::extract::Path;
use axum::extract::Query;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use leptos::prelude::*;
use serde::Deserialize;
use serde_json::Value;

use crate::api_client::ApiFailure;
use crate::app_shell::AppShell;
use crate::caller::Caller;
use crate::edit_outcome;
use crate::edit_outcome::Outcome;
use crate::metadata_editor_page;
use crate::page_error::PageError;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::page_shell::Page;
use crate::posted_form::PostedForm;
use crate::translations::Translations;
use crate::user_data_change;
use crate::web_state::WebState;

/// The largest upload (lyrics are text).
pub const MAX_UPLOAD_BYTES: usize = 2 * 1000 * 1000;

/// The file types jellyfin-web's uploader takes.
const EXTENSIONS: [&str; 2] = ["lrc", "txt"];

/// Ticks (100 ns) in a second.
const TICKS_PER_SECOND: i64 = 10_000_000;

/// The page's query: a search asked for (and `failed`, `Outcome`'s).
#[derive(Debug, Default, Deserialize)]
pub struct SearchQuery {
    #[serde(default)]
    search: Option<String>,
}

/// `GET /web/item/{id}/lyrics`.
pub async fn show(
    State(state): State<WebState>,
    Path(id): Path<String>,
    Query(outcome): Query<Outcome>,
    Query(query): Query<SearchQuery>,
    caller: Caller,
) -> Result<Response, PageError> {
    let shell = metadata_editor_page::editor_shell(&state, &caller, &id).await?;
    let item: Value = state.api.get(&caller, &format!("/Items/{id}")).await?;
    let current = match state
        .api
        .get::<Value>(&caller, &format!("/Audio/{id}/Lyrics"))
        .await
    {
        Ok(lyrics) => Some(lyrics),
        Err(ApiFailure::Status(StatusCode::NOT_FOUND)) => None,
        Err(failure) => return Err(PageError(failure)),
    };
    let results = if query.search.is_some() {
        let path = format!("/Audio/{id}/RemoteSearch/Lyrics");
        Some(state.api.get::<Vec<Value>>(&caller, &path).await)
    } else {
        None
    };
    let text = caller.translations();
    let title = item
        .get("Name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let heading = title.clone();
    let failed = outcome.failed().then(|| {
        let message = if outcome.forbidden() {
            text.get("FoxdenLyricsNeedPermission")
        } else {
            text.get("ErrorDefault")
        };
        view! { <p class="settings-hint" role="alert">{message}</p> }
    });
    let spoilers = shell.spoilers;
    let display = shell.display;
    let body = move || {
        let back = format!("web/item/{id}");
        let shown = current
            .as_ref()
            .map(|lyrics| current_lyrics(&id, lyrics, text));
        let changes = view! {
            {upload_form(&id, text)}
            {search_form(&id, text)}
            {results.map(|results| search_results(&id, results, text))}
        };
        view! {
            <AppShell shell=shell>
                <h1 class="page-title">{text.get("EditLyrics")}": "{heading}</h1>
                <p><a href=back>{text.get("ButtonBack")}</a></p>
                {failed}
                {shown}
                {changes}
            </AppShell>
        }
    };
    let page = Page {
        title: &title,
        caller: &caller,
        options: &state.options,
        hydration: Hydration::None,
        spoilers,
        display,
    };
    Ok(page_shell::render(page, body))
}

/// The track's lyrics, one line each with its time when synced, and the
/// button deleting them.
fn current_lyrics(id: &str, lyrics: &Value, text: Translations) -> AnyView {
    let delete = {
        let action = format!("web/item/{id}/lyrics/delete");
        view! {
            <button class="button secondary" type="button" popovertarget="delete-lyrics">{text.get("Delete")}</button>
            <div class="menu confirm" id="delete-lyrics" popover="auto">
                <p><strong>{text.get("HeaderDeleteLyrics")}</strong></p>
                <p>{text.get("ConfirmDeleteLyrics")}</p>
                <form method="post" action=action>
                    <button class="button danger" type="submit">{text.get("Delete")}</button>
                </form>
            </div>
        }
    };
    view! {
        <h2>{text.get("Lyrics")}</h2>
        <pre class="lyrics-text">{lyrics_text(lyrics)}</pre>
        {delete}
    }
    .into_any()
}

/// A `LyricDto`'s lines, each after its `[mm:ss.xx]` start when it has
/// one (jellyfin-web's `getLyricsText`).
fn lyrics_text(lyrics: &Value) -> String {
    let mut lines = Vec::new();
    for line in lyrics
        .get("Lyrics")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let words = line.get("Text").and_then(Value::as_str).unwrap_or_default();
        match line.get("Start").and_then(Value::as_i64) {
            Some(start) => {
                let minutes = start / (60 * TICKS_PER_SECOND);
                let seconds = start % (60 * TICKS_PER_SECOND) / TICKS_PER_SECOND;
                let hundredths = start % TICKS_PER_SECOND / 100_000;
                lines.push(format!(
                    "[{minutes:02}:{seconds:02}.{hundredths:02}] {words}"
                ));
            }
            None => lines.push(words.to_owned()),
        }
    }
    lines.join("\n")
}

/// The form uploading a lyrics file.
fn upload_form(id: &str, text: Translations) -> impl IntoView + use<> {
    let action = format!("web/item/{id}/lyrics");
    let accept = EXTENSIONS
        .map(|extension| format!(".{extension}"))
        .join(",");
    view! {
        <form class="settings-form" method="post" action=action enctype="multipart/form-data">
            <h2>{text.get("HeaderAddLyrics")}</h2>
            <input type="file" name="file" accept=accept required=""/>
            <button class="button" type="submit">{text.get("Upload")}</button>
        </form>
    }
}

/// The button searching the lyrics providers (a plain link: the search
/// changes nothing).
fn search_form(id: &str, text: Translations) -> impl IntoView + use<> {
    let action = format!("web/item/{id}/lyrics");
    view! {
        <form class="settings-form" method="get" action=action>
            <h2>{text.get("SearchForLyrics")}</h2>
            <input type="hidden" name="search" value="1"/>
            <button class="button" type="submit">{text.get("Search")}</button>
        </form>
    }
}

/// The search's results, each with its details, a preview and a button
/// downloading it.
fn search_results(
    id: &str,
    results: Result<Vec<Value>, ApiFailure>,
    text: Translations,
) -> AnyView {
    let results = match results {
        Ok(results) => results,
        Err(ApiFailure::Status(StatusCode::FORBIDDEN)) => {
            return view! { <p class="settings-hint" role="alert">{text.get("FoxdenLyricsNeedPermission")}</p> }
                .into_any();
        }
        Err(_) => {
            return view! { <p class="settings-hint" role="alert">{text.get("ErrorDefault")}</p> }
                .into_any();
        }
    };
    if results.is_empty() {
        return view! { <p class="settings-hint">{text.get("NoLyricsSearchResultsFound")}</p> }
            .into_any();
    }
    let mut rows = Vec::with_capacity(results.len());
    for result in &results {
        if let Some(row) = search_result(id, result, text) {
            rows.push(row);
        }
    }
    view! { <ul class="lyrics-results">{rows}</ul> }.into_any()
}

/// One search result.
fn search_result(id: &str, result: &Value, text: Translations) -> Option<AnyView> {
    let lyric_id = result.get("Id")?.as_str()?.to_owned();
    let provider = result
        .get("ProviderName")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let lyrics = result.get("Lyrics");
    let metadata = lyrics.and_then(|lyrics| lyrics.get("Metadata"));
    let part = |key: &str| {
        metadata
            .and_then(|metadata| metadata.get(key))
            .and_then(Value::as_str)
            .unwrap_or_default()
    };
    let name = format!("{} - {} - {}", part("Artist"), part("Album"), part("Title"));
    let length = metadata
        .and_then(|metadata| metadata.get("Length"))
        .and_then(Value::as_i64)
        .map(|ticks| {
            let seconds = ticks / TICKS_PER_SECOND;
            format!(
                "{}: {}:{:02}",
                text.get("LabelDuration"),
                seconds / 60,
                seconds % 60
            )
        });
    let synced = metadata
        .and_then(|metadata| metadata.get("IsSynced"))
        .and_then(Value::as_bool)
        .unwrap_or_default();
    let synced = format!(
        "{}: {}",
        text.get("LabelIsSynced"),
        if synced { "True" } else { "False" }
    );
    let preview = lyrics.map(lyrics_text).unwrap_or_default();
    let action = format!("web/item/{id}/lyrics/download");
    Some(
        view! {
            <li class="lyrics-result">
                <div><strong>{provider}</strong></div>
                <div>{name}</div>
                <div class="muted">{length}</div>
                <div class="muted">{synced}</div>
                <details>
                    <summary>{text.get("Preview")}</summary>
                    <pre class="lyrics-text">{preview}</pre>
                </details>
                <form method="post" action=action>
                    <input type="hidden" name="id" value=lyric_id/>
                    <button class="button secondary" type="submit">{text.get("Download")}</button>
                </form>
            </li>
        }
        .into_any(),
    )
}

/// `POST /web/item/{id}/lyrics`: uploads the posted file.
pub async fn upload(
    State(state): State<WebState>,
    Path(id): Path<String>,
    caller: Caller,
    headers: HeaderMap,
    mut multipart: Multipart,
) -> Result<Response, PageError> {
    if user_data_change::is_cross_site(&headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    metadata_editor_page::editor_shell(&state, &caller, &id).await?;
    let page = page_of(&id);
    let mut file = None;
    while let Ok(Some(field)) = multipart.next_field().await {
        if field.name() == Some("file") {
            let name = field.file_name().map(str::to_owned);
            if let (Some(name), Ok(data)) = (name, field.text().await) {
                file = Some((name, data));
            }
        }
    }
    let Some((name, data)) =
        file.filter(|(name, data)| has_lyrics_extension(name) && !data.is_empty())
    else {
        return Ok(edit_outcome::back(&caller, &page, true));
    };
    let file_name: String = form_urlencoded::byte_serialize(name.as_bytes()).collect();
    let path = format!("/Audio/{id}/Lyrics?fileName={file_name}");
    let saved = state
        .api
        .post_text(&caller, &path, "text/plain", data)
        .await;
    edit_outcome::finish(&caller, &page, saved)
}

/// Whether `name` ends in an extension jellyfin-web's uploader takes.
fn has_lyrics_extension(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, extension)| EXTENSIONS.contains(&extension.to_ascii_lowercase().as_str()))
}

/// `POST /web/item/{id}/lyrics/delete`.
pub async fn delete(
    State(state): State<WebState>,
    Path(id): Path<String>,
    caller: Caller,
    headers: HeaderMap,
) -> Result<Response, PageError> {
    if user_data_change::is_cross_site(&headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    metadata_editor_page::editor_shell(&state, &caller, &id).await?;
    let deleted = state
        .api
        .delete(&caller, &format!("/Audio/{id}/Lyrics"))
        .await;
    edit_outcome::finish(&caller, &page_of(&id), deleted)
}

/// `POST /web/item/{id}/lyrics/download` (`id`, a search result's).
pub async fn download(
    State(state): State<WebState>,
    Path(id): Path<String>,
    caller: Caller,
    headers: HeaderMap,
    body: String,
) -> Result<Response, PageError> {
    if user_data_change::is_cross_site(&headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    metadata_editor_page::editor_shell(&state, &caller, &id).await?;
    let page = page_of(&id);
    let form = PostedForm::parse(&body);
    let Some(lyric_id) = form.text("id").filter(|lyric_id| is_lyric_id(lyric_id)) else {
        return Ok(edit_outcome::back(&caller, &page, true));
    };
    let path = format!("/Audio/{id}/RemoteSearch/Lyrics/{lyric_id}");
    let downloaded = state.api.post_empty(&caller, &path).await;
    edit_outcome::finish(&caller, &page, downloaded)
}

/// Whether `lyric_id` stays one path segment (provider ids are hex,
/// digits, letters and underscores).
fn is_lyric_id(lyric_id: &str) -> bool {
    lyric_id
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

/// The editor's page below `/web/`.
fn page_of(id: &str) -> String {
    format!("item/{id}/lyrics")
}
