//! "Add to playlist" (`/web/add/playlist?id=...`), as jellyfin-web's
//! `playlisteditor`: the items (`id`, repeated) go into a playlist the
//! user may edit (`GET /Playlists/{id}/Users/{userId}`, `CanEdit`) or a
//! new one, named and public or not (`POST /Playlists`), then the
//! playlist's page opens. Without script it is a page of its own where
//! jellyfin-web opens a dialog.

use axum::extract::RawQuery;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use futures_util::future;
use leptos::prelude::*;
use serde_json::Value;

use crate::api_client::ApiClient;
use crate::app_shell::AppShell;
use crate::caller::Caller;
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

/// The page below `/web/`.
const PAGE: &str = "add/playlist";

/// A playlist the items may go into.
struct Target {
    id: String,
    name: String,
}

/// `GET /web/add/playlist?id=...`.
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
    let targets = editable_playlists(&state.api, &caller, &shell.user_id).await?;
    let text = caller.translations();
    let failed = form.has("failed");
    let ids: Vec<String> = ids.into_iter().map(str::to_owned).collect();
    let spoilers = shell.spoilers;
    let display = shell.display;
    let title = text.get("HeaderAddToPlaylist");
    let body = move || {
        view! {
            <AppShell shell=shell>
                <h1 class="page-title">{title}</h1>
                {add_form(&ids, targets, failed, text)}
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

/// The user's playlists they may add to, by name.
async fn editable_playlists(
    api: &ApiClient,
    caller: &Caller,
    user_id: &str,
) -> Result<Vec<Target>, PageError> {
    let path = format!(
        "/Items?userId={user_id}&IncludeItemTypes=Playlist&SortBy=SortName&Recursive=true&EnableUserData=false"
    );
    let found: Value = api.get(caller, &path).await?;
    let mut playlists = Vec::new();
    for item in found
        .get("Items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let (Some(id), Some(name)) = (
            item.get("Id").and_then(Value::as_str),
            item.get("Name").and_then(Value::as_str),
        ) else {
            continue;
        };
        playlists.push(Target {
            id: id.to_owned(),
            name: name.to_owned(),
        });
    }
    let checks = playlists.iter().map(|playlist| async move {
        let path = format!("/Playlists/{}/Users/{user_id}", playlist.id);
        api.get::<Value>(caller, &path)
            .await
            .ok()
            .and_then(|access| access.get("CanEdit").and_then(Value::as_bool))
            .unwrap_or_default()
    });
    let editable = future::join_all(checks).await;
    Ok(playlists
        .into_iter()
        .zip(editable)
        .filter_map(|(playlist, editable)| editable.then_some(playlist))
        .collect())
}

/// The form: the playlist (or a new one, its name and whether it is
/// public), the items as hidden fields.
fn add_form(
    ids: &[String],
    targets: Vec<Target>,
    failed: bool,
    text: Translations,
) -> impl IntoView + use<> {
    let hidden = ids
        .iter()
        .map(|id| view! { <input type="hidden" name="id" value=id.clone()/> })
        .collect_view();
    let mut options = vec![view! { <option value="">{text.get("OptionNew")}</option> }.into_any()];
    for target in targets {
        options.push(view! { <option value=target.id>{target.name}</option> }.into_any());
    }
    let failed = failed
        .then(|| view! { <p class="settings-hint" role="alert">{text.get("ErrorDefault")}</p> });
    view! {
        <form class="settings-form" method="post" action="web/add/playlist">
            {failed}
            {hidden}
            <label class="settings-field">
                {text.get("LabelPlaylist")}
                <select name="playlist">{options}</select>
            </label>
            <label class="settings-field">
                {text.get("LabelName")}
                <input class="text-field" type="text" name="name" autocomplete="off"/>
            </label>
            <label class="settings-toggle">
                <input type="checkbox" name="public" value="true"/>
                {text.get("PlaylistPublic")}
            </label>
            <p class="settings-hint">{text.get("PlaylistPublicDescription")}</p>
            <button class="button" type="submit">{text.get("Add")}</button>
        </form>
    }
}

/// `POST /web/add/playlist`: adds the items, or makes a playlist of
/// them, and opens it.
pub async fn save(
    State(state): State<WebState>,
    caller: Caller,
    headers: HeaderMap,
    body: String,
) -> Result<Response, PageError> {
    if user_data_change::is_cross_site(&headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let form = PostedForm::parse(&body);
    let Some(ids) = user_data_change::selected_ids(&form).filter(|ids| !ids.is_empty()) else {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    };
    let shell = ShellData::load(&state.api, &caller).await?;
    let user_id = shell.user_id;
    let joined = ids.join(",");
    let target = match form.text("playlist") {
        Some(playlist) if user_data_change::is_item_id(&playlist) => {
            let path = format!("/Playlists/{playlist}/Items?ids={joined}&userId={user_id}");
            state.api.post_empty(&caller, &path).await?;
            playlist
        }
        Some(_) => return Ok(StatusCode::BAD_REQUEST.into_response()),
        None => {
            let Some(name) = form.text("name") else {
                return Ok(again(&caller, PAGE, &ids));
            };
            let dto = serde_json::json!({
                "Name": name,
                "IsPublic": form.has("public"),
                "Ids": ids,
                "UserId": user_id,
            });
            let created: Value = state.api.post(&caller, "/Playlists", &dto).await?;
            let Some(id) = created.get("Id").and_then(Value::as_str) else {
                return Ok(again(&caller, PAGE, &ids));
            };
            id.to_owned()
        }
    };
    Ok(Redirect::to(&caller.base().web(&format!("item/{target}"))).into_response())
}

/// The form at `page` (below `/web/`) again for `ids`, saying it failed
/// (a new playlist or collection without a name).
pub fn again(caller: &Caller, page: &str, ids: &[&str]) -> Response {
    let mut query = form_urlencoded::Serializer::new(String::new());
    for id in ids {
        query.append_pair("id", id);
    }
    query.append_pair("failed", "1");
    Redirect::to(&caller.base().web(&format!("{page}?{}", query.finish()))).into_response()
}
