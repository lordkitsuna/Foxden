//! The dashboard's libraries (`/web/dashboard/libraries`), as
//! jellyfin-web's: each library with its type and folders, and Manage,
//! Scan, Rename and Remove (asked first); Scan All Libraries; and the
//! add page (`/web/dashboard/libraries/add`: name, content type, a first
//! folder chosen in the folder browser), which creates the library and
//! scans it (`POST /Library/VirtualFolders?refreshLibrary=true`).

use axum::extract::Query;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use foxden_model::generated::enums::CollectionTypeOptions;
use foxden_model::generated::objects::VirtualFolderInfo;
use leptos::prelude::*;
use serde::Deserialize;

use crate::api_client::ApiClient;
use crate::api_client::ApiFailure;
use crate::app_shell::AppShell;
use crate::caller::Caller;
use crate::dashboard_nav::DashboardFrame;
use crate::dashboard_nav::DashboardPage;
use crate::dashboard_page;
use crate::folder_browser::FolderBrowser;
use crate::folder_browser::FolderListing;
use crate::folder_browser::FolderTarget;
use crate::page_error::PageError;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::page_shell::Page;
use crate::posted_form::PostedForm;
use crate::translations::Translations;
use crate::user_data_change;
use crate::web_state::WebState;

/// A content type a library can have.
pub struct ContentType {
    /// The API's value.
    pub value: &'static str,
    /// Its label's string key.
    pub label: &'static str,
}

/// jellyfin-web's content types in its order, without books (ADR 0068);
/// home video libraries hold videos only, labelled "Videos".
pub const CONTENT_TYPES: [ContentType; 6] = [
    ContentType {
        value: "movies",
        label: "Movies",
    },
    ContentType {
        value: "music",
        label: "TabMusic",
    },
    ContentType {
        value: "tvshows",
        label: "Shows",
    },
    ContentType {
        value: "homevideos",
        label: "HeaderVideos",
    },
    ContentType {
        value: "musicvideos",
        label: "MusicVideos",
    },
    ContentType {
        value: "mixed",
        label: "MixedMoviesShows",
    },
];

/// The label key of a library's content type.
pub fn content_type_label(kind: Option<CollectionTypeOptions>) -> &'static str {
    if kind == Some(CollectionTypeOptions::Books) {
        return "Books";
    }
    let value = kind.map(CollectionTypeOptions::as_str).unwrap_or_default();
    CONTENT_TYPES
        .iter()
        .find(|content_type| content_type.value == value)
        .map_or("Other", |content_type| content_type.label)
}

/// A name for a query string.
pub fn encoded(value: &str) -> String {
    form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

/// `GET /web/dashboard/libraries`.
pub async fn show(State(state): State<WebState>, caller: Caller) -> Result<Response, PageError> {
    let shell = dashboard_page::admin_shell(&state.api, &caller).await?;
    let libraries: Vec<VirtualFolderInfo> =
        state.api.get(&caller, "/Library/VirtualFolders").await?;
    let text = caller.translations();
    let title = text.get("HeaderLibraries");
    let spoilers = shell.spoilers;
    let display = shell.display;
    let body = move || {
        view! {
            <AppShell shell=shell>
                <h1 class="page-title">{title}</h1>
                <DashboardFrame current=DashboardPage::Libraries>
                    <div class="dashboard-actions">
                        <a class="button" href="web/dashboard/libraries/add?">{text.get("ButtonAddMediaLibrary")}</a>
                        <form method="post" action="web/dashboard/scan" data-in-place="">
                            <button class="button secondary" type="submit">{text.get("ButtonScanAllLibraries")}</button>
                        </form>
                    </div>
                    <ul class="user-list">
                        {libraries.into_iter().map(|library| view! { <LibraryRow library=library/> }).collect_view()}
                    </ul>
                </DashboardFrame>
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

/// One library and its actions.
#[component]
fn LibraryRow(library: VirtualFolderInfo) -> impl IntoView {
    let text = expect_context::<Translations>();
    let name = library.name.clone().unwrap_or_default();
    let key = library.item_id.clone().unwrap_or_default();
    let query = encoded(&name);
    let locations = library.locations.clone().unwrap_or_default();
    let (rename_id, remove_id) = (format!("rename-{key}"), format!("remove-{key}"));
    let scan = library.item_id.clone().map(|id| {
        view! {
            <form method="post" action=format!("web/dashboard/libraries/scan?id={id}") data-in-place="">
                <button class="button secondary" type="submit">{text.get("ScanLibrary")}</button>
            </form>
        }
    });
    // Made by another client or the importer: it stays empty (ADR 0068).
    let books = (library.collection_type == Some(CollectionTypeOptions::Books))
        .then(|| view! { <span class="muted">{text.get("FoxdenBooksNotKept")}</span> });
    view! {
        <li class="user-row library-row">
            <span class="user-text">
                <a href=format!("web/dashboard/libraries/manage?name={query}")><strong>{name.clone()}</strong></a>
                <span class="pill">{text.get(content_type_label(library.collection_type))}</span>
                {locations.iter().map(|location| view! { <code class="muted">{location.clone()}</code> }).collect_view()}
                {books}
            </span>
            <span class="dashboard-actions">
                {scan}
                <button class="button secondary" type="button" popovertarget=rename_id.clone()>{text.get("ButtonRename")}</button>
                <button class="button secondary" type="button" popovertarget=remove_id.clone()>{text.get("ButtonRemove")}</button>
            </span>
            <div class="menu confirm" id=rename_id popover="auto">
                <form method="post" action=format!("web/dashboard/libraries/rename?name={query}") data-in-place="" class="settings-form">
                    <label class="settings-field">
                        {text.get("LabelNewName")}
                        <input class="text-field" type="text" name="new-name" value=name required=""/>
                    </label>
                    <p class="settings-hint">{text.get("MessageRenameMediaFolder")}</p>
                    <button class="button" type="submit">{text.get("ButtonRename")}</button>
                </form>
            </div>
            <div class="menu confirm" id=remove_id popover="auto">
                <p><strong>{text.get("HeaderRemoveMediaFolder")}</strong></p>
                <p>{text.get("MessageAreYouSureYouWishToRemoveMediaFolder")}</p>
                <p>{text.get("MessageTheFollowingLocationWillBeRemovedFromLibrary")}</p>
                {locations.into_iter().map(|location| view! { <p><code>{location}</code></p> }).collect_view()}
                <form method="post" action=format!("web/dashboard/libraries/remove?name={query}") data-in-place="">
                    <button class="button danger" type="submit">{text.get("ButtonRemove")}</button>
                </form>
            </div>
        </li>
    }
}

/// A library named in the query (`?name=`), or an item (`?id=`).
#[derive(Debug, Default, Deserialize)]
pub struct LibraryQuery {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub id: Option<String>,
}

/// `POST /web/dashboard/libraries/scan?id=`: refreshes the library's
/// item recursively, as jellyfin-web's "Scan library".
pub async fn scan(
    State(state): State<WebState>,
    Query(query): Query<LibraryQuery>,
    caller: Caller,
    headers: HeaderMap,
) -> Result<Response, PageError> {
    let Some(id) = query.id.filter(|id| user_data_change::is_item_id(id)) else {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    };
    act(&state, &caller, &headers, async {
        let path = format!(
            "/Items/{id}/Refresh?Recursive=true&ImageRefreshMode=Default&MetadataRefreshMode=Default&ReplaceAllImages=false&ReplaceAllMetadata=false"
        );
        state.api.post_empty(&caller, &path).await
    })
    .await
}

/// `POST /web/dashboard/libraries/rename?name=` (`new-name`).
pub async fn rename(
    State(state): State<WebState>,
    Query(query): Query<LibraryQuery>,
    caller: Caller,
    headers: HeaderMap,
    body: String,
) -> Result<Response, PageError> {
    let form = PostedForm::parse(&body);
    let (Some(name), Some(new_name)) = (query.name, form.text("new-name")) else {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    };
    act(&state, &caller, &headers, async {
        let path = format!(
            "/Library/VirtualFolders/Name?name={}&newName={}&refreshLibrary=true",
            encoded(&name),
            encoded(&new_name)
        );
        state.api.post_empty(&caller, &path).await
    })
    .await
}

/// `POST /web/dashboard/libraries/remove?name=`.
pub async fn remove(
    State(state): State<WebState>,
    Query(query): Query<LibraryQuery>,
    caller: Caller,
    headers: HeaderMap,
) -> Result<Response, PageError> {
    let Some(name) = query.name else {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    };
    act(&state, &caller, &headers, async {
        let path = format!(
            "/Library/VirtualFolders?name={}&refreshLibrary=true",
            encoded(&name)
        );
        state.api.delete(&caller, &path).await
    })
    .await
}

/// Runs an administrator's change, then back to the list.
async fn act(
    state: &WebState,
    caller: &Caller,
    headers: &HeaderMap,
    change: impl Future<Output = Result<(), ApiFailure>>,
) -> Result<Response, PageError> {
    if user_data_change::is_cross_site(headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    dashboard_page::admin_shell(&state.api, caller).await?;
    change.await?;
    Ok(Redirect::to(&caller.base().web("dashboard/libraries")).into_response())
}

/// What the add page was given so far.
#[derive(Debug, Default, Deserialize)]
pub struct AddQuery {
    #[serde(default)]
    pub name: String,
    #[serde(default, rename = "type")]
    pub content_type: String,
    #[serde(default)]
    pub path: String,
    /// A folder clicked in the folder browser: shown in place of `path`.
    #[serde(default)]
    pub browse: String,
}

impl AddQuery {
    /// The folder to show.
    pub fn folder(&self) -> &str {
        if self.browse.is_empty() {
            &self.path
        } else {
            &self.browse
        }
    }
}

/// The add form's id: the folder browser's buttons submit it.
pub const ADD_FORM: &str = "library-add";

/// The add form (content type, name, folder) and the folder browser at
/// the folder typed; it browses with GET (a folder clicked submits the
/// form, keeping what was typed) and posts to `action`.
pub fn add_library_form(
    query: &AddQuery,
    listing: FolderListing,
    action: &'static str,
    text: Translations,
) -> impl IntoView + use<> {
    let types = CONTENT_TYPES
        .iter()
        .map(|content_type| {
            let selected = content_type.value == query.content_type;
            view! { <option value=content_type.value selected=selected>{text.get(content_type.label)}</option> }
        })
        .collect_view();
    view! {
        <form class="settings-form config-form" id=ADD_FORM method="get" action=action>
            <label class="settings-field">
                {text.get("LabelContentType")}
                <select name="type">{types}</select>
            </label>
            <label class="settings-field">
                {text.get("LabelName")}
                <input class="text-field" type="text" name="name" value=query.name.clone()/>
            </label>
            <label class="settings-field">
                {text.get("LabelFolder")}
                <input class="text-field" type="text" name="path" value=listing.path.clone()/>
            </label>
            <div class="dashboard-actions">
                <button class="button secondary" type="submit">{text.get("ButtonSelectDirectory")}</button>
                <button class="button" type="submit" formmethod="post">{text.get("ButtonOk")}</button>
            </div>
        </form>
        <FolderBrowser listing=listing to=FolderTarget::Form(ADD_FORM)/>
    }
}

/// `GET /web/dashboard/libraries/add?name=&type=&path=`: the form, and
/// the folder browser at `path`.
pub async fn show_add(
    State(state): State<WebState>,
    Query(query): Query<AddQuery>,
    caller: Caller,
) -> Result<Response, PageError> {
    let shell = dashboard_page::admin_shell(&state.api, &caller).await?;
    let listing = FolderListing::load(&state.api, &caller, query.folder()).await?;
    let text = caller.translations();
    let title = text.get("ButtonAddMediaLibrary");
    let spoilers = shell.spoilers;
    let display = shell.display;
    let body = move || {
        let form = add_library_form(&query, listing, "web/dashboard/libraries/add", text);
        view! {
            <AppShell shell=shell>
                <h1 class="page-title">{title}</h1>
                <DashboardFrame current=DashboardPage::Libraries>{form}</DashboardFrame>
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

/// `POST /web/dashboard/libraries/add` (`name`, `type`, `path`).
pub async fn add(
    State(state): State<WebState>,
    caller: Caller,
    headers: HeaderMap,
    body: String,
) -> Result<Response, PageError> {
    let form = PostedForm::parse(&body);
    if library_name(&form).is_none() {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    }
    act(
        &state,
        &caller,
        &headers,
        create_library(&state.api, &caller, &form),
    )
    .await
}

/// The name of the library the add form posted: the one typed, else its
/// folder's (`/mnt/Anime`: "Anime"); `None` without a folder.
pub fn library_name(form: &PostedForm) -> Option<String> {
    let path = form.text("path")?;
    if let Some(name) = form.text("name") {
        return Some(name);
    }
    let folder = path
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .filter(|folder| !folder.is_empty())?;
    Some(folder.to_owned())
}

/// Creates the library the add form posted (a folder, and a name or the
/// folder's) and scans it.
pub async fn create_library(
    api: &ApiClient,
    caller: &Caller,
    form: &PostedForm,
) -> Result<(), ApiFailure> {
    let name = library_name(form).unwrap_or_default();
    let path = form.text("path").unwrap_or_default();
    let content_type = form
        .value("type")
        .filter(|value| CONTENT_TYPES.iter().any(|known| known.value == *value))
        .unwrap_or_default();
    let options = serde_json::json!({ "LibraryOptions": { "PathInfos": [{ "Path": path }] } });
    let request = format!(
        "/Library/VirtualFolders?name={}&collectionType={}&refreshLibrary=true",
        encoded(&name),
        encoded(content_type)
    );
    api.post_ignoring_answer(caller, &request, &options).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_types_read_as_jellyfin_web_shows_them() {
        assert_eq!(
            content_type_label(Some(CollectionTypeOptions::Tvshows)),
            "Shows"
        );
        assert_eq!(
            content_type_label(Some(CollectionTypeOptions::Boxsets)),
            "Other"
        );
        assert_eq!(content_type_label(None), "Other");
        assert_eq!(
            content_type_label(Some(CollectionTypeOptions::Books)),
            "Books",
            "shown, though not offered"
        );
        assert!(CONTENT_TYPES.iter().all(|kind| kind.value != "books"));
        assert_eq!(encoded("Kids & Family"), "Kids+%26+Family");
    }

    #[test]
    fn a_library_without_a_name_takes_its_folders() {
        let name = |body: &str| library_name(&PostedForm::parse(body));
        assert_eq!(
            name("name=&type=&path=%2Fmnt%2FAnime").as_deref(),
            Some("Anime")
        );
        assert_eq!(
            name("name=&path=%2Fmnt%2FAnime%2F").as_deref(),
            Some("Anime")
        );
        assert_eq!(
            name("name=Shows&path=%2Fmnt%2FTV").as_deref(),
            Some("Shows")
        );
        assert_eq!(name("name=Shows&path="), None, "no folder");
        assert_eq!(name("name=&path=%2F"), None, "the root has no name");
    }
}
