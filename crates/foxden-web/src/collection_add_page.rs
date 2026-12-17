//! "Add to collection" (`/web/add/collection?id=...`), as jellyfin-web's
//! `collectionEditor`, for users managing collections (jellyfin-web
//! offers it to administrators too, but the API asks them for
//! `EnableCollectionManagement` like anyone, which the user DTO
//! reports): the items (`id`, repeated) go into a collection
//! (`POST /Collections/{id}/Items`) or a new one (`POST /Collections`),
//! then the collection's page opens. New collections are locked, as
//! jellyfin-web makes them by default; its "search for metadata" box is
//! left out, as the server has no metadata providers (ADR 0060).

use axum::extract::RawQuery;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use leptos::prelude::*;
use serde_json::Value;

use crate::api_client::ApiFailure;
use crate::app_shell::AppShell;
use crate::caller::Caller;
use crate::page_error::PageError;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::page_shell::Page;
use crate::playlist_add_page;
use crate::posted_form::PostedForm;
use crate::shell_data::Section;
use crate::shell_data::ShellData;
use crate::translations::Translations;
use crate::user_data_change;
use crate::web_state::WebState;

/// The page below `/web/`.
const PAGE: &str = "add/collection";

/// A collection the items may go into.
struct Target {
    id: String,
    name: String,
}

/// `GET /web/add/collection?id=...`.
pub async fn show(
    State(state): State<WebState>,
    RawQuery(query): RawQuery,
    caller: Caller,
) -> Result<Response, PageError> {
    let form = PostedForm::parse(query.as_deref().unwrap_or_default());
    let Some(ids) = user_data_change::selected_ids(&form).filter(|ids| !ids.is_empty()) else {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    };
    let shell = collection_shell(&state, &caller).await?;
    let path = format!(
        "/Items?userId={}&IncludeItemTypes=BoxSet&SortBy=SortName&Recursive=true&EnableUserData=false",
        shell.user_id
    );
    let found: Value = state.api.get(&caller, &path).await?;
    let mut targets = Vec::new();
    for item in found
        .get("Items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let (Some(id), Some(name)) = (
            item.get("Id").and_then(Value::as_str),
            item.get("Name").and_then(Value::as_str),
        ) {
            targets.push(Target {
                id: id.to_owned(),
                name: name.to_owned(),
            });
        }
    }
    let text = caller.translations();
    let failed = form.has("failed");
    let ids: Vec<String> = ids.into_iter().map(str::to_owned).collect();
    let spoilers = shell.spoilers;
    let display = shell.display;
    let title = text.get("HeaderAddToCollection");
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

/// The page's frame, for users managing collections.
async fn collection_shell(state: &WebState, caller: &Caller) -> Result<ShellData, PageError> {
    let shell = ShellData::load(&state.api, caller).await?;
    if !shell.manages_collections {
        return Err(PageError(ApiFailure::Status(StatusCode::FORBIDDEN)));
    }
    Ok(shell.in_section(Section::Other))
}

/// The form: the collection (or a new one and its name), the items as
/// hidden fields.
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
        <form class="settings-form" method="post" action="web/add/collection">
            {failed}
            {hidden}
            <p class="settings-hint">{text.get("NewCollectionHelp")}</p>
            <label class="settings-field">
                {text.get("LabelCollection")}
                <select name="collection">{options}</select>
            </label>
            <label class="settings-field">
                {text.get("LabelName")}
                <input class="text-field" type="text" name="name" autocomplete="off"/>
                <span class="settings-hint">{text.get("NewCollectionNameExample")}</span>
            </label>
            <button class="button" type="submit">{text.get("ButtonOk")}</button>
        </form>
    }
}

/// `POST /web/add/collection`: adds the items, or makes a collection of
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
    collection_shell(&state, &caller).await?;
    let joined = ids.join(",");
    let target = match form.text("collection") {
        Some(collection) if user_data_change::is_item_id(&collection) => {
            let path = format!("/Collections/{collection}/Items?Ids={joined}");
            state.api.post_empty(&caller, &path).await?;
            collection
        }
        Some(_) => return Ok(StatusCode::BAD_REQUEST.into_response()),
        None => {
            let Some(name) = form.text("name") else {
                return Ok(playlist_add_page::again(&caller, PAGE, &ids));
            };
            let name: String = form_urlencoded::byte_serialize(name.as_bytes()).collect();
            let path = format!("/Collections?Name={name}&IsLocked=true&Ids={joined}");
            let created: Value = state.api.post(&caller, &path, &Value::Null).await?;
            let Some(id) = created.get("Id").and_then(Value::as_str) else {
                return Ok(playlist_add_page::again(&caller, PAGE, &ids));
            };
            id.to_owned()
        }
    };
    Ok(Redirect::to(&caller.base().web(&format!("item/{target}"))).into_response())
}
