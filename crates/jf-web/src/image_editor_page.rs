//! The image editor (`/web/item/{id}/images`), for administrators, as
//! jellyfin-web's `imageeditor`: the item's images
//! (`GET /Items/{id}/Images`) with a button deleting each, backdrops in
//! their order with buttons moving them
//! (`POST /Items/{id}/Images/Backdrop/{index}/Index`), and a form
//! uploading one (`POST /Items/{id}/Images/{type}`, base64 as
//! jellyfin-web sends it). Remote images are not searched: the server
//! has no image providers, where jellyfin-web hides the search too.

use axum::extract::Multipart;
use axum::extract::Path;
use axum::extract::Query;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use leptos::prelude::*;
use serde::Deserialize;
use serde_json::Value;

use crate::api_client::ApiFailure;
use crate::app_shell::AppShell;
use crate::caller::Caller;
use crate::metadata_editor_page;
use crate::page_error::PageError;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::page_shell::Page;
use crate::posted_form::PostedForm;
use crate::translations::Translations;
use crate::user_data_change;
use crate::web_state::WebState;

/// The largest upload: its base64 stays within the API's body limit.
pub const MAX_UPLOAD_BYTES: usize = 22 * 1000 * 1000;

/// The types jellyfin-web's uploader offers, each also its label's key.
const UPLOAD_TYPES: [&str; 10] = [
    "Primary", "Art", "Backdrop", "Banner", "Box", "BoxRear", "Disc", "Logo", "Menu", "Thumb",
];

/// What the page says after a change (`?failed=1`).
#[derive(Debug, Default, Deserialize)]
pub struct Outcome {
    #[serde(default)]
    failed: Option<String>,
}

/// One of the item's images.
struct Picture {
    kind: String,
    index: Option<i64>,
    tag: String,
    width: Option<i64>,
    height: Option<i64>,
}

impl Picture {
    /// An entry of `GET /Items/{id}/Images`.
    fn from_info(info: &Value) -> Option<Self> {
        Some(Self {
            kind: info.get("ImageType")?.as_str()?.to_owned(),
            index: info.get("ImageIndex").and_then(Value::as_i64),
            tag: info
                .get("ImageTag")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            width: info.get("Width").and_then(Value::as_i64),
            height: info.get("Height").and_then(Value::as_i64),
        })
    }

    /// The image's path below the item (`{type}` or `{type}/{index}`).
    fn path(&self) -> String {
        match self.index {
            Some(index) => format!("{}/{index}", self.kind),
            None => self.kind.clone(),
        }
    }
}

/// `GET /web/item/{id}/images`.
pub async fn show(
    State(state): State<WebState>,
    Path(id): Path<String>,
    Query(outcome): Query<Outcome>,
    caller: Caller,
) -> Result<Response, PageError> {
    let shell = metadata_editor_page::editor_shell(&state, &caller, &id).await?;
    let item: Value = state.api.get(&caller, &format!("/Items/{id}")).await?;
    let infos: Vec<Value> = state
        .api
        .get(&caller, &format!("/Items/{id}/Images"))
        .await?;
    let mut pictures: Vec<Picture> = infos.iter().filter_map(Picture::from_info).collect();
    pictures.retain(|picture| picture.kind != "Chapter");
    let (mut backdrops, others): (Vec<Picture>, Vec<Picture>) = pictures
        .into_iter()
        .partition(|picture| picture.kind == "Backdrop");
    backdrops.sort_by_key(|picture| picture.index);
    let text = caller.translations();
    let title = item
        .get("Name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let heading = title.clone();
    let failed = outcome
        .failed
        .map(|_| view! { <p class="settings-hint" role="alert">{text.get("ErrorDefault")}</p> });
    let spoilers = shell.spoilers;
    let body = move || {
        let backdrop_count = backdrops.len();
        let images = cards(&id, others, None, text);
        let backdrops = cards(&id, backdrops, Some(backdrop_count), text);
        let upload = upload_form(&id, text);
        let back = format!("web/item/{id}");
        view! {
            <AppShell shell=shell>
                <h1 class="page-title">{text.get("EditImages")}": "{heading}</h1>
                <p><a href=back>{text.get("ButtonBack")}</a></p>
                {failed}
                <h2>{text.get("Images")}</h2>
                <div class="image-cards">{images}</div>
                <h2>{text.get("Backdrops")}</h2>
                <div class="image-cards">{backdrops}</div>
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
    };
    Ok(page_shell::render(page, body))
}

/// The cards of `pictures`; backdrops (`backdrops` counts them) get
/// buttons moving them.
fn cards(
    id: &str,
    pictures: Vec<Picture>,
    backdrops: Option<usize>,
    text: Translations,
) -> Vec<AnyView> {
    let mut cards = Vec::with_capacity(pictures.len());
    for picture in pictures {
        cards.push(card(id, &picture, backdrops, text));
    }
    cards
}

/// One image: a preview, its type and size, its buttons.
fn card(id: &str, picture: &Picture, backdrops: Option<usize>, text: Translations) -> AnyView {
    let source = format!(
        "Items/{id}/Images/{}?tag={}&maxWidth=400",
        picture.path(),
        picture.tag
    );
    let label = type_label(&picture.kind, text);
    let size = match (picture.width, picture.height) {
        (Some(width), Some(height)) if width > 0 && height > 0 => format!("{width} × {height}"),
        _ => String::new(),
    };
    let index = picture
        .index
        .map(|index| index.to_string())
        .unwrap_or_default();
    let moves = backdrops.zip(picture.index).map(|(count, at)| {
        let left = (at > 0).then(|| move_form(id, at, at - 1, "MoveLeft", "‹", text));
        let last = i64::try_from(count).unwrap_or(i64::MAX) - 1;
        let right = (at < last).then(|| move_form(id, at, at + 1, "MoveRight", "›", text));
        view! { {left} {right} }
    });
    let confirm = format!("delete-{}-{index}", picture.kind);
    let delete_action = format!("web/item/{id}/images/delete");
    view! {
        <figure class="image-card">
            <img src=source alt=label.clone() loading="lazy"/>
            <figcaption>
                <strong>{label}</strong>
                <span class="muted">{size}</span>
            </figcaption>
            <div class="actions">
                {moves}
                <button class="button secondary" type="button" popovertarget=confirm.clone()>{text.get("Delete")}</button>
                <div class="menu confirm" id=confirm popover="auto">
                    <p><strong>{text.get("DeleteImage")}</strong></p>
                    <p>{text.get("DeleteImageConfirmation")}</p>
                    <form method="post" action=delete_action>
                        <input type="hidden" name="type" value=picture.kind.clone()/>
                        <input type="hidden" name="index" value=index/>
                        <button class="button danger" type="submit">{text.get("Delete")}</button>
                    </form>
                </div>
            </div>
        </figure>
    }
    .into_any()
}

/// A button moving backdrop `from` to `to`.
fn move_form(
    id: &str,
    from: i64,
    to: i64,
    title: &'static str,
    arrow: &'static str,
    text: Translations,
) -> impl IntoView + use<> {
    let action = format!("web/item/{id}/images/move");
    let title = text.get(title);
    view! {
        <form class="inline-form" method="post" action=action>
            <input type="hidden" name="index" value=from.to_string()/>
            <input type="hidden" name="to" value=to.to_string()/>
            <button class="round-button" type="submit" title=title aria-label=title>{arrow}</button>
        </form>
    }
}

/// The form uploading an image of a chosen type.
fn upload_form(id: &str, text: Translations) -> impl IntoView + use<> {
    let action = format!("web/item/{id}/images");
    let options = UPLOAD_TYPES
        .into_iter()
        .map(|kind| view! { <option value=kind>{text.get(kind)}</option> })
        .collect_view();
    view! {
        <form class="settings-form" method="post" action=action enctype="multipart/form-data">
            <h2>{text.get("HeaderUploadImage")}</h2>
            <label class="settings-field">
                {text.get("LabelImageType")}
                <select name="type">{options}</select>
            </label>
            <input type="file" name="file" accept="image/*" required=""/>
            <button class="button" type="submit">{text.get("Upload")}</button>
        </form>
    }
}

/// An image type's translated name (as it is, for types without one).
fn type_label(kind: &str, text: Translations) -> String {
    match UPLOAD_TYPES.into_iter().find(|known| *known == kind) {
        Some(known) => text.get(known).to_owned(),
        None => kind.to_owned(),
    }
}

/// `POST /web/item/{id}/images`: uploads the posted file.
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
    let mut kind = None;
    let mut file = None;
    while let Ok(Some(field)) = multipart.next_field().await {
        match field.name() {
            Some("type") => kind = field.text().await.ok(),
            Some("file") => {
                let content_type = field.content_type().unwrap_or_default().to_owned();
                if let Ok(bytes) = field.bytes().await {
                    file = Some((content_type, bytes));
                }
            }
            _ => {}
        }
    }
    let kind = kind.filter(|kind| UPLOAD_TYPES.contains(&kind.as_str()));
    let (Some(kind), Some((content_type, bytes))) = (kind, file) else {
        return Ok(back(&caller, &id, true));
    };
    if bytes.is_empty() {
        return Ok(back(&caller, &id, true));
    }
    let encoded = {
        use base64::Engine;

        base64::engine::general_purpose::STANDARD.encode(&bytes)
    };
    let path = format!("/Items/{id}/Images/{kind}");
    let saved = state
        .api
        .post_text(&caller, &path, &content_type, encoded)
        .await;
    finish(&caller, &id, saved)
}

/// `POST /web/item/{id}/images/delete` (`type`, `index`).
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
    metadata_editor_page::editor_shell(&state, &caller, &id).await?;
    let form = PostedForm::parse(&body);
    let Some(kind) = form.text("type").filter(|kind| is_image_type(kind)) else {
        return Ok(back(&caller, &id, true));
    };
    let path = match form
        .text("index")
        .and_then(|index| index.parse::<u32>().ok())
    {
        Some(index) => format!("/Items/{id}/Images/{kind}/{index}"),
        None => format!("/Items/{id}/Images/{kind}"),
    };
    let deleted = state.api.delete(&caller, &path).await;
    finish(&caller, &id, deleted)
}

/// `POST /web/item/{id}/images/move` (`index`, `to`): moves a backdrop.
pub async fn move_backdrop(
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
    let form = PostedForm::parse(&body);
    let number = |name: &str| form.text(name).and_then(|value| value.parse::<u32>().ok());
    let (Some(index), Some(to)) = (number("index"), number("to")) else {
        return Ok(back(&caller, &id, true));
    };
    let path = format!("/Items/{id}/Images/Backdrop/{index}/Index?newIndex={to}");
    let moved = state.api.post_empty(&caller, &path).await;
    finish(&caller, &id, moved)
}

/// Whether `kind` is an image type (letters only, so it stays one path
/// segment; the API checks the rest).
fn is_image_type(kind: &str) -> bool {
    !kind.is_empty() && kind.bytes().all(|byte| byte.is_ascii_alphabetic())
}

/// Back to the editor after a change; a refused change says so, other
/// failures are the page's.
fn finish(
    caller: &Caller,
    id: &str,
    result: Result<(), ApiFailure>,
) -> Result<Response, PageError> {
    match result {
        Ok(()) => Ok(back(caller, id, false)),
        Err(ApiFailure::Status(StatusCode::BAD_REQUEST | StatusCode::NOT_FOUND)) => {
            Ok(back(caller, id, true))
        }
        Err(failure) => Err(PageError(failure)),
    }
}

/// The editor, saying the change failed when `failed`.
fn back(caller: &Caller, id: &str, failed: bool) -> Response {
    let query = if failed { "?failed=1" } else { "" };
    Redirect::to(&caller.base().web(&format!("item/{id}/images{query}"))).into_response()
}
