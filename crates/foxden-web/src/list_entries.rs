//! A playlist's entries on its page, in order, and a collection's items
//! for removal, without script (jellyfin-web drags playlist entries and
//! removes through each card's menu). Users who may edit a playlist
//! (`GET /Playlists/{id}/Users/{userId}`, `CanEdit`) move entries up and
//! down (`POST /Playlists/{id}/Items/{entryId}/Move/{newIndex}`) and
//! remove them (`DELETE /Playlists/{id}/Items?entryIds=`); users
//! managing collections remove items from a collection
//! (`DELETE /Collections/{id}/Items?ids=`) in a list folded below its
//! cards.

use axum::extract::Path;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use foxden_model::generated::enums::BaseItemKind;
use foxden_model::generated::objects::BaseItemDto;
use foxden_model::generated::objects::BaseItemDtoQueryResult;
use leptos::prelude::*;
use serde_json::Value;

use crate::api_client::ApiClient;
use crate::api_client::ApiFailure;
use crate::caller::Caller;
use crate::page_error::PageError;
use crate::posted_form::PostedForm;
use crate::shell_data::ShellData;
use crate::translations::Translations;
use crate::user_data_change;
use crate::web_state::WebState;

/// Which list the entries are of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ListKind {
    Playlist,
    Collection,
}

/// One entry: the item, and in a playlist its entry id.
#[derive(Debug, Clone)]
struct Entry {
    /// The playlist entry's id, or the item's in a collection.
    entry_id: String,
    item_id: String,
    name: String,
}

/// A list's entries and whether the user may change them.
#[derive(Debug, Clone)]
pub struct ListEntries {
    kind: ListKind,
    list_id: String,
    entries: Vec<Entry>,
    editable: bool,
}

impl ListEntries {
    /// The entries of `item` when it is a playlist, or of a collection
    /// the user may change; none otherwise.
    pub async fn load(
        api: &ApiClient,
        caller: &Caller,
        item: &BaseItemDto,
        shell: &ShellData,
    ) -> Result<Option<Self>, ApiFailure> {
        let list_id = item.id.to_string();
        let user_id = &shell.user_id;
        match item.r#type {
            BaseItemKind::Playlist => {
                let path = format!("/Playlists/{list_id}/Items?userId={user_id}");
                let access = format!("/Playlists/{list_id}/Users/{user_id}");
                let (found, access) = futures_util::join!(
                    api.get::<BaseItemDtoQueryResult>(caller, &path),
                    api.get::<Value>(caller, &access),
                );
                let editable = access
                    .ok()
                    .and_then(|access| access.get("CanEdit").and_then(Value::as_bool))
                    .unwrap_or_default();
                let entries = found?
                    .items
                    .into_iter()
                    .map(|entry| Entry {
                        entry_id: entry.playlist_item_id.clone().unwrap_or_default(),
                        item_id: entry.id.to_string(),
                        name: entry.name.unwrap_or_default(),
                    })
                    .collect();
                Ok(Some(Self {
                    kind: ListKind::Playlist,
                    list_id,
                    entries,
                    editable,
                }))
            }
            BaseItemKind::BoxSet if shell.manages_collections => {
                let path =
                    format!("/Items?ParentId={list_id}&EnableImages=false&EnableUserData=false");
                let found = api.get::<BaseItemDtoQueryResult>(caller, &path).await?;
                let entries = found
                    .items
                    .into_iter()
                    .map(|entry| {
                        let item_id = entry.id.to_string();
                        Entry {
                            entry_id: item_id.clone(),
                            item_id,
                            name: entry.name.unwrap_or_default(),
                        }
                    })
                    .collect();
                Ok(Some(Self {
                    kind: ListKind::Collection,
                    list_id,
                    entries,
                    editable: true,
                }))
            }
            _ => Ok(None),
        }
    }
}

/// A playlist's entries, or a collection's folded list for removal.
#[component]
pub fn ListEntriesView(list: ListEntries) -> impl IntoView {
    let text = expect_context::<Translations>();
    let count = list.entries.len();
    let mut rows = Vec::with_capacity(count);
    for (index, entry) in list.entries.iter().enumerate() {
        rows.push(entry_row(&list, index, entry, text));
    }
    match list.kind {
        ListKind::Playlist => {
            let empty = rows.is_empty().then(
                || view! { <p class="settings-hint">{text.get("MessageNoItemsAvailable")}</p> },
            );
            view! {
                <section class="list-entries">
                    <h2>{text.get("Items")}</h2>
                    {empty}
                    <ol class="entry-list">{rows}</ol>
                </section>
            }
            .into_any()
        }
        ListKind::Collection => view! {
            <details class="list-entries">
                <summary>{text.get("RemoveFromCollection")}</summary>
                <ul class="entry-list">{rows}</ul>
            </details>
        }
        .into_any(),
    }
}

/// One entry with its buttons (when the list may be changed).
fn entry_row(list: &ListEntries, index: usize, entry: &Entry, text: Translations) -> AnyView {
    let href = format!("web/item/{}", entry.item_id);
    let controls = list.editable.then(|| {
        let base = format!("web/list/{}", list.list_id);
        let moves = (list.kind == ListKind::Playlist).then(|| {
            let up = (index > 0).then(|| move_button(&base, &entry.entry_id, index - 1, "Up", "↑", text));
            let last = list.entries.len() - 1;
            let down = (index < last).then(|| move_button(&base, &entry.entry_id, index + 1, "Down", "↓", text));
            view! { {up} {down} }
        });
        let remove_label = match list.kind {
            ListKind::Playlist => text.get("RemoveFromPlaylist"),
            ListKind::Collection => text.get("RemoveFromCollection"),
        };
        let kind = match list.kind {
            ListKind::Playlist => "playlist",
            ListKind::Collection => "collection",
        };
        view! {
            {moves}
            <form class="inline-form" method="post" action=format!("{base}/remove")>
                <input type="hidden" name="kind" value=kind/>
                <input type="hidden" name="entry" value=entry.entry_id.clone()/>
                <button class="round-button" type="submit" title=remove_label aria-label=remove_label>"✕"</button>
            </form>
        }
    });
    view! {
        <li class="entry">
            <a href=href>{entry.name.clone()}</a>
            <span class="entry-controls">{controls}</span>
        </li>
    }
    .into_any()
}

/// A button moving playlist entry `entry` to `to`.
fn move_button(
    base: &str,
    entry: &str,
    to: usize,
    title: &'static str,
    arrow: &'static str,
    text: Translations,
) -> impl IntoView + use<> {
    let title = text.get(title);
    view! {
        <form class="inline-form" method="post" action=format!("{base}/move")>
            <input type="hidden" name="entry" value=entry.to_owned()/>
            <input type="hidden" name="to" value=to.to_string()/>
            <button class="round-button" type="submit" title=title aria-label=title>{arrow}</button>
        </form>
    }
}

/// Whether `entry` is a playlist entry or item id (letters and digits).
fn is_entry_id(entry: &str) -> bool {
    !entry.is_empty()
        && entry
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

/// `POST /web/list/{id}/move` (`entry`, `to`): moves a playlist entry.
pub async fn move_entry(
    State(state): State<WebState>,
    Path(id): Path<String>,
    caller: Caller,
    headers: HeaderMap,
    body: String,
) -> Result<Response, PageError> {
    if user_data_change::is_cross_site(&headers) || !user_data_change::is_item_id(&id) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let form = PostedForm::parse(&body);
    let entry = form.text("entry").filter(|entry| is_entry_id(entry));
    let to = form.text("to").and_then(|to| to.parse::<u32>().ok());
    let (Some(entry), Some(to)) = (entry, to) else {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    };
    let path = format!("/Playlists/{id}/Items/{entry}/Move/{to}");
    state.api.post_empty(&caller, &path).await?;
    Ok(back(&caller, &id))
}

/// `POST /web/list/{id}/remove` (`kind`, `entry`): removes an entry from
/// a playlist or an item from a collection.
pub async fn remove_entry(
    State(state): State<WebState>,
    Path(id): Path<String>,
    caller: Caller,
    headers: HeaderMap,
    body: String,
) -> Result<Response, PageError> {
    if user_data_change::is_cross_site(&headers) || !user_data_change::is_item_id(&id) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let form = PostedForm::parse(&body);
    let Some(entry) = form.text("entry").filter(|entry| is_entry_id(entry)) else {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    };
    let path = match form.value("kind") {
        Some("playlist") => format!("/Playlists/{id}/Items?entryIds={entry}"),
        Some("collection") => format!("/Collections/{id}/Items?ids={entry}"),
        _ => return Ok(StatusCode::BAD_REQUEST.into_response()),
    };
    state.api.delete(&caller, &path).await?;
    Ok(back(&caller, &id))
}

/// The list's page.
fn back(caller: &Caller, id: &str) -> Response {
    Redirect::to(&caller.base().web(&format!("item/{id}"))).into_response()
}
