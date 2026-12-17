//! The subtitle editor (`/web/item/{id}/subtitles`), as jellyfin-web's
//! `subtitleeditor`, for administrators and users managing subtitles
//! (`canEditSubtitles`): the video's subtitle tracks, a button deleting
//! each external one for administrators
//! (`DELETE /Videos/{id}/Subtitles/{index}` needs elevation), and for
//! users managing subtitles a form uploading one
//! (`POST /Videos/{id}/Subtitles`: language, forced, hearing impaired,
//! the file as base64 and its extension as the format). No search: the
//! server has no subtitle providers.

use axum::extract::Multipart;
use axum::extract::Path;
use axum::extract::Query;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use leptos::prelude::*;
use serde_json::Value;

use crate::api_client::ApiFailure;
use crate::app_shell::AppShell;
use crate::caller::Caller;
use crate::edit_outcome;
use crate::edit_outcome::Outcome;
use crate::page_error::PageError;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::page_shell::Page;
use crate::posted_form::PostedForm;
use crate::shell_data::Section;
use crate::shell_data::ShellData;
use crate::translations::Translations;
use crate::user_data_change;
use crate::web_state::WebState;

/// The largest upload: its base64 stays within the API's body limit.
pub const MAX_UPLOAD_BYTES: usize = 22 * 1000 * 1000;

/// The file types jellyfin-web's uploader takes (`isValidSubtitleFile`).
const EXTENSIONS: [&str; 6] = ["sub", "srt", "vtt", "ass", "ssa", "mks"];

/// One subtitle track of the video.
struct Track {
    index: i64,
    title: String,
    /// The file of an external track (only those can be deleted).
    path: Option<String>,
}

impl Track {
    /// A subtitle entry of the item's `MediaStreams`.
    fn from_stream(stream: &Value) -> Option<Self> {
        if stream.get("Type").and_then(Value::as_str) != Some("Subtitle") {
            return None;
        }
        Some(Self {
            index: stream.get("Index")?.as_i64()?,
            title: stream
                .get("DisplayTitle")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            path: stream
                .get("Path")
                .and_then(Value::as_str)
                .filter(|path| !path.is_empty())
                .map(str::to_owned),
        })
    }
}

/// `GET /web/item/{id}/subtitles`.
pub async fn show(
    State(state): State<WebState>,
    Path(id): Path<String>,
    Query(outcome): Query<Outcome>,
    caller: Caller,
) -> Result<Response, PageError> {
    let shell = editor_shell(&state, &caller, &id).await?;
    let item: Value = state.api.get(&caller, &format!("/Items/{id}")).await?;
    let cultures: Vec<Value> = state.api.get(&caller, "/Localization/Cultures").await?;
    let tracks: Vec<Track> = item
        .get("MediaStreams")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Track::from_stream)
        .collect();
    let text = caller.translations();
    let title = item
        .get("Name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let heading = title.clone();
    let failed = outcome
        .failed()
        .then(|| view! { <p class="settings-hint" role="alert">{text.get("ErrorDefault")}</p> });
    let spoilers = shell.spoilers;
    let display = shell.display;
    let deletes = shell.is_administrator;
    let uploads = shell.manages_subtitles;
    let body = move || {
        let list = (!tracks.is_empty()).then(|| {
            let rows = tracks
                .iter()
                .map(|track| track_row(&id, track, deletes, text))
                .collect_view();
            view! {
                <h2>{text.get("MySubtitles")}</h2>
                <ul class="subtitle-list">{rows}</ul>
            }
        });
        let upload = uploads.then(|| upload_form(&id, &cultures, text));
        let back = format!("web/item/{id}");
        view! {
            <AppShell shell=shell>
                <h1 class="page-title">{text.get("EditSubtitles")}": "{heading}</h1>
                <p><a href=back>{text.get("ButtonBack")}</a></p>
                {failed}
                {list}
                {upload}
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

/// A track: its title, its file, a button deleting an external one
/// when `deletes`.
fn track_row(id: &str, track: &Track, deletes: bool, text: Translations) -> impl IntoView + use<> {
    let delete = track.path.as_ref().filter(|_| deletes).map(|_| {
        let confirm = format!("delete-subtitle-{}", track.index);
        let action = format!("web/item/{id}/subtitles/delete");
        view! {
            <button class="button secondary" type="button" popovertarget=confirm.clone()>{text.get("Delete")}</button>
            <div class="menu confirm" id=confirm popover="auto">
                <p>{text.get("MessageAreYouSureDeleteSubtitles")}</p>
                <form method="post" action=action>
                    <input type="hidden" name="index" value=track.index.to_string()/>
                    <button class="button danger" type="submit">{text.get("Delete")}</button>
                </form>
            </div>
        }
    });
    let path = track.path.clone();
    view! {
        <li class="subtitle-track">
            <div>
                <div>{track.title.clone()}</div>
                <div class="muted">{path}</div>
            </div>
            {delete}
        </li>
    }
}

/// The form uploading a subtitle file.
fn upload_form(id: &str, cultures: &[Value], text: Translations) -> impl IntoView + use<> {
    let action = format!("web/item/{id}/subtitles");
    let mut languages = vec![view! { <option value="">""</option> }.into_any()];
    for culture in cultures {
        let (Some(code), Some(name)) = (
            culture
                .get("ThreeLetterISOLanguageName")
                .and_then(Value::as_str),
            culture.get("DisplayName").and_then(Value::as_str),
        ) else {
            continue;
        };
        languages
            .push(view! { <option value=code.to_owned()>{name.to_owned()}</option> }.into_any());
    }
    let accept = EXTENSIONS
        .map(|extension| format!(".{extension}"))
        .join(",");
    view! {
        <form class="settings-form" method="post" action=action enctype="multipart/form-data">
            <h2>{text.get("HeaderUploadSubtitle")}</h2>
            <input type="file" name="file" accept=accept required=""/>
            <label class="settings-field">
                {text.get("LabelLanguage")}
                <select name="language" required="">{languages}</select>
            </label>
            <label class="settings-toggle">
                <input type="checkbox" name="forced" value="true"/>
                {text.get("LabelIsForced")}
            </label>
            <label class="settings-toggle">
                <input type="checkbox" name="hearing_impaired" value="true"/>
                {text.get("LabelIsHearingImpaired")}
            </label>
            <button class="button" type="submit">{text.get("Upload")}</button>
        </form>
    }
}

/// A posted upload's fields.
#[derive(Default)]
struct Upload {
    language: Option<String>,
    forced: bool,
    hearing_impaired: bool,
    file_name: Option<String>,
    data: Vec<u8>,
}

impl Upload {
    /// Reads the multipart form (what cannot be read is left out).
    async fn read(multipart: &mut Multipart) -> Self {
        let mut upload = Self::default();
        while let Ok(Some(field)) = multipart.next_field().await {
            match field.name() {
                Some("language") => upload.language = field.text().await.ok(),
                Some("forced") => upload.forced = true,
                Some("hearing_impaired") => upload.hearing_impaired = true,
                Some("file") => {
                    upload.file_name = field.file_name().map(str::to_owned);
                    if let Ok(bytes) = field.bytes().await {
                        upload.data = bytes.to_vec();
                    }
                }
                _ => {}
            }
        }
        upload
    }

    /// The file's format: its extension, when jellyfin-web takes it.
    fn format(&self) -> Option<String> {
        let name = self.file_name.as_deref()?;
        let (_, extension) = name.rsplit_once('.')?;
        let extension = extension.to_ascii_lowercase();
        EXTENSIONS
            .contains(&extension.as_str())
            .then_some(extension)
    }
}

/// `POST /web/item/{id}/subtitles`: uploads the posted file.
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
    editor_shell(&state, &caller, &id).await?;
    let upload = Upload::read(&mut multipart).await;
    let page = page_of(&id);
    let language = upload
        .language
        .as_deref()
        .filter(|language| !language.is_empty());
    let (Some(language), Some(format)) = (language, upload.format()) else {
        return Ok(edit_outcome::back(&caller, &page, true));
    };
    if upload.data.is_empty() {
        return Ok(edit_outcome::back(&caller, &page, true));
    }
    let data = {
        use base64::Engine;

        base64::engine::general_purpose::STANDARD.encode(&upload.data)
    };
    let dto = serde_json::json!({
        "Language": language,
        "Format": format,
        "IsForced": upload.forced,
        "IsHearingImpaired": upload.hearing_impaired,
        "Data": data,
    });
    let saved = state
        .api
        .post_ignoring_answer(&caller, &format!("/Videos/{id}/Subtitles"), &dto)
        .await;
    edit_outcome::finish(&caller, &page, saved)
}

/// `POST /web/item/{id}/subtitles/delete` (`index`).
pub async fn delete(
    State(state): State<WebState>,
    Path(id): Path<String>,
    caller: Caller,
    headers: HeaderMap,
    body: String,
) -> Result<Response, PageError> {
    if user_data_change::is_cross_site(&headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    editor_shell(&state, &caller, &id).await?;
    let page = page_of(&id);
    let form = PostedForm::parse(&body);
    let Some(index) = form
        .text("index")
        .and_then(|index| index.parse::<u32>().ok())
    else {
        return Ok(edit_outcome::back(&caller, &page, true));
    };
    let deleted = state
        .api
        .delete(&caller, &format!("/Videos/{id}/Subtitles/{index}"))
        .await;
    edit_outcome::finish(&caller, &page, deleted)
}

/// The editor's page below `/web/`.
fn page_of(id: &str) -> String {
    format!("item/{id}/subtitles")
}

/// The page's frame, for administrators and users managing subtitles
/// (jellyfin-web's `canEditSubtitles`).
async fn editor_shell(state: &WebState, caller: &Caller, id: &str) -> Result<ShellData, PageError> {
    if !user_data_change::is_item_id(id) {
        return Err(PageError(ApiFailure::Status(StatusCode::NOT_FOUND)));
    }
    let shell = ShellData::load(&state.api, caller).await?;
    if !shell.is_administrator && !shell.manages_subtitles {
        return Err(PageError(ApiFailure::Status(StatusCode::FORBIDDEN)));
    }
    Ok(shell.in_section(Section::Other))
}
