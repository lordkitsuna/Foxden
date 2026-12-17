//! One library's management (`/web/dashboard/libraries/manage?name=`),
//! as jellyfin-web's library editor, reduced to what our server honours:
//! its folders (add one through the folder browser, remove one) and the
//! options our scans use (real time monitoring, the metadata language
//! and country, for movies automatic collections, for movies and shows
//! embedded titles and subtitles, for
//! shows embedded episode numbers, the specials' season name and series
//! grouping, for music the artist tag and tag delimiters).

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
use serde_json::Value;

use crate::api_client::ApiClient;
use crate::api_client::ApiFailure;
use crate::app_shell::AppShell;
use crate::caller::Caller;
use crate::config_form;
use crate::config_form::Choice;
use crate::config_form::ConfigField;
use crate::config_form::ConfigSection;
use crate::config_form::FieldKind;
use crate::dashboard_nav::DashboardFrame;
use crate::dashboard_nav::DashboardPage;
use crate::dashboard_page;
use crate::folder_browser::FolderBrowser;
use crate::folder_browser::FolderListing;
use crate::folder_browser::FolderTarget;
use crate::libraries_page;
use crate::page_error::PageError;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::page_shell::Page;
use crate::posted_form::PostedForm;
use crate::server_settings_page;
use crate::translations::Translations;
use crate::user_data_change;
use crate::web_state::WebState;

/// The library and, for the folder browser, a path.
#[derive(Debug, Default, Deserialize)]
pub struct ManageQuery {
    #[serde(default)]
    name: String,
    #[serde(default)]
    path: String,
}

/// The library named `name`.
async fn find(
    api: &ApiClient,
    caller: &Caller,
    name: &str,
) -> Result<VirtualFolderInfo, ApiFailure> {
    let libraries: Vec<VirtualFolderInfo> = api.get(caller, "/Library/VirtualFolders").await?;
    libraries
        .into_iter()
        .find(|library| library.name.as_deref() == Some(name))
        .ok_or(ApiFailure::Status(StatusCode::NOT_FOUND))
}

/// The LRCLIB lyrics provider's name (the server's `LRCLIB_LYRICS`).
const LRCLIB_LYRICS: &str = "LrcLib Lyrics";

/// The options the form shows for a library of `kind`.
async fn option_sections(
    api: &ApiClient,
    caller: &Caller,
    kind: Option<CollectionTypeOptions>,
) -> Result<Vec<ConfigSection>, ApiFailure> {
    let (languages, countries) = server_settings_page::metadata_choices(api, caller).await?;
    let mut fields = vec![
        ConfigField::new(
            "EnableRealtimeMonitor",
            "LabelEnableRealtimeMonitor",
            FieldKind::Flag,
        )
        .with_help("LabelEnableRealtimeMonitorHelp"),
        ConfigField::new(
            "PreferredMetadataLanguage",
            "LabelMetadataDownloadLanguage",
            FieldKind::Choice(languages),
        ),
        ConfigField::new(
            "MetadataCountryCode",
            "LabelCountry",
            FieldKind::Choice(countries),
        ),
    ];
    fields.extend(video_fields(kind, caller.translations()));
    fields.extend(type_fields(kind));
    Ok(vec![ConfigSection {
        title: "ManageLibrary",
        fields,
    }])
}

/// The options of movie and show libraries: automatic collections
/// (movies), embedded titles, a show's episode numbers and which
/// embedded subtitles to keep.
fn video_fields(kind: Option<CollectionTypeOptions>, text: Translations) -> Vec<ConfigField> {
    let shows = kind == Some(CollectionTypeOptions::Tvshows);
    let movies = kind == Some(CollectionTypeOptions::Movies);
    if !shows && !movies {
        return Vec::new();
    }
    let mut fields = Vec::new();
    if movies {
        fields.push(
            ConfigField::new(
                "AutomaticallyAddToCollection",
                "LabelAutomaticallyAddToCollection",
                FieldKind::Flag,
            )
            .with_help("LabelAutomaticallyAddToCollectionHelp"),
        );
    }
    fields.extend([
        ConfigField::new(
            "EnableEmbeddedTitles",
            "PreferEmbeddedTitlesOverFileNames",
            FieldKind::Flag,
        )
        .with_help("PreferEmbeddedTitlesOverFileNamesHelp"),
        ConfigField::new(
            "EnableEmbeddedExtrasTitles",
            "PreferEmbeddedExtrasTitlesOverFileNames",
            FieldKind::Flag,
        )
        .with_help("PreferEmbeddedExtrasTitlesOverFileNamesHelp"),
    ]);
    if shows {
        fields.push(
            ConfigField::new(
                "EnableEmbeddedEpisodeInfos",
                "PreferEmbeddedEpisodeInfosOverFileNames",
                FieldKind::Flag,
            )
            .with_help("PreferEmbeddedEpisodeInfosOverFileNamesHelp"),
        );
    }
    let mut subtitles = Vec::new();
    for (value, label) in [
        ("AllowAll", "AllowEmbeddedSubtitlesAllowAllOption"),
        ("AllowText", "AllowEmbeddedSubtitlesAllowTextOption"),
        ("AllowImage", "AllowEmbeddedSubtitlesAllowImageOption"),
        ("AllowNone", "AllowEmbeddedSubtitlesAllowNoneOption"),
    ] {
        subtitles.push(Choice {
            value: value.to_owned(),
            label: text.get(label).to_owned(),
        });
    }
    fields.push(
        ConfigField::new(
            "AllowEmbeddedSubtitles",
            "AllowEmbeddedSubtitles",
            FieldKind::Choice(subtitles),
        )
        .with_help("AllowEmbeddedSubtitlesHelp"),
    );
    fields
}

/// The options of libraries of `kind` alone.
fn type_fields(kind: Option<CollectionTypeOptions>) -> Vec<ConfigField> {
    match kind {
        Some(CollectionTypeOptions::Tvshows) => vec![
            ConfigField::new(
                "SeasonZeroDisplayName",
                "LabelSpecialSeasonsDisplayName",
                FieldKind::Text,
            ),
            ConfigField::new(
                "EnableAutomaticSeriesGrouping",
                "OptionAutomaticallyGroupSeries",
                FieldKind::Flag,
            )
            .with_help("OptionAutomaticallyGroupSeriesHelp"),
        ],
        Some(CollectionTypeOptions::Music) => vec![
            ConfigField::new(
                "PreferNonstandardArtistsTag",
                "PreferNonstandardArtistsTag",
                FieldKind::Flag,
            )
            .with_help("PreferNonstandardArtistsTagHelp"),
            ConfigField::new(
                "UseCustomTagDelimiters",
                "UseCustomTagDelimiters",
                FieldKind::Flag,
            )
            .with_help("UseCustomTagDelimitersHelp"),
            ConfigField::new(
                "CustomTagDelimiters",
                "LabelCustomTagDelimiters",
                FieldKind::List,
            )
            .with_help("LabelCustomTagDelimitersHelp"),
            ConfigField::new(
                "DelimiterWhitelist",
                "LabelDelimiterWhitelist",
                FieldKind::List,
            ),
            // LRCLIB, off unless ticked (ADR 0067).
            ConfigField::new(
                "DisabledLyricFetchers",
                "LabelLyricDownloaders",
                FieldKind::Unticked(vec![Choice {
                    value: LRCLIB_LYRICS.to_owned(),
                    label: LRCLIB_LYRICS.to_owned(),
                }]),
            )
            .with_help("LyricDownloadersHelp"),
        ],
        _ => Vec::new(),
    }
}

/// `GET /web/dashboard/libraries/manage?name=&path=`.
pub async fn show(
    State(state): State<WebState>,
    Query(query): Query<ManageQuery>,
    caller: Caller,
) -> Result<Response, PageError> {
    let shell = dashboard_page::admin_shell(&state.api, &caller).await?;
    let library = find(&state.api, &caller, &query.name).await?;
    let (sections, listing) = futures_util::join!(
        option_sections(&state.api, &caller, library.collection_type),
        FolderListing::load(&state.api, &caller, &query.path),
    );
    let (sections, listing) = (sections?, listing?);
    let options = serde_json::to_value(&library.library_options).unwrap_or(Value::Null);
    let text = caller.translations();
    let title = query.name.clone();
    let name = libraries_page::encoded(&query.name);
    let spoilers = shell.spoilers;
    let display = shell.display;
    let body = move || {
        let folders = library
            .locations
            .clone()
            .unwrap_or_default()
            .into_iter()
            .map(|location| folder_row(&name, location, text))
            .collect_view();
        let options_form = config_form::render(
            sections,
            &options,
            &format!("web/dashboard/libraries/options?name={name}"),
            text,
        );
        view! {
            <AppShell shell=shell>
                <h1 class="page-title">{query.name.clone()}</h1>
                <DashboardFrame current=DashboardPage::Libraries>
                    <h2>{text.get("HeaderLibraryFolders")}</h2>
                    <ul class="folder-list">{folders}</ul>
                    <form class="settings-form config-form" method="get" action="web/dashboard/libraries/manage">
                        <input type="hidden" name="name" value=query.name.clone()/>
                        <label class="settings-field">
                            {text.get("LabelFolder")}
                            <input class="text-field" type="text" name="path" value=listing.path.clone()/>
                        </label>
                        <div class="dashboard-actions">
                            <button class="button secondary" type="submit">{text.get("ButtonSelectDirectory")}</button>
                            <button class="button" type="submit" formmethod="post" formaction=format!("web/dashboard/libraries/folder/add?name={name}")>{text.get("Add")}</button>
                        </div>
                    </form>
                    <FolderBrowser listing=listing to=FolderTarget::Link(format!("web/dashboard/libraries/manage?name={name}"))/>
                    {options_form}
                </DashboardFrame>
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

/// One folder of the library, with its remove button.
fn folder_row(name: &str, location: String, text: Translations) -> impl IntoView + use<> {
    let action = format!(
        "web/dashboard/libraries/folder/remove?name={name}&path={}",
        libraries_page::encoded(&location)
    );
    view! {
        <li>
            <code>{location}</code>
            <form method="post" action=action data-in-place="">
                <button class="button secondary" type="submit">{text.get("ButtonRemove")}</button>
            </form>
        </li>
    }
}

/// `POST /web/dashboard/libraries/folder/add?name=` (`path`).
pub async fn add_folder(
    State(state): State<WebState>,
    Query(query): Query<ManageQuery>,
    caller: Caller,
    headers: HeaderMap,
    body: String,
) -> Result<Response, PageError> {
    let Some(path) = PostedForm::parse(&body).text("path") else {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    };
    let request = serde_json::json!({ "Name": query.name, "PathInfo": { "Path": path } });
    change(&state, &caller, &headers, &query.name, async {
        state
            .api
            .post_ignoring_answer(
                &caller,
                "/Library/VirtualFolders/Paths?refreshLibrary=true",
                &request,
            )
            .await
    })
    .await
}

/// `POST /web/dashboard/libraries/folder/remove?name=&path=`.
pub async fn remove_folder(
    State(state): State<WebState>,
    Query(query): Query<ManageQuery>,
    caller: Caller,
    headers: HeaderMap,
) -> Result<Response, PageError> {
    let path = format!(
        "/Library/VirtualFolders/Paths?name={}&path={}&refreshLibrary=true",
        libraries_page::encoded(&query.name),
        libraries_page::encoded(&query.path)
    );
    change(&state, &caller, &headers, &query.name, async {
        state.api.delete(&caller, &path).await
    })
    .await
}

/// `POST /web/dashboard/libraries/options?name=`.
pub async fn save_options(
    State(state): State<WebState>,
    Query(query): Query<ManageQuery>,
    caller: Caller,
    headers: HeaderMap,
    body: String,
) -> Result<Response, PageError> {
    change(&state, &caller, &headers, &query.name, async {
        let library = find(&state.api, &caller, &query.name).await?;
        let sections = option_sections(&state.api, &caller, library.collection_type).await?;
        let mut options = serde_json::to_value(&library.library_options).unwrap_or(Value::Null);
        config_form::apply(&sections, &mut options, &PostedForm::parse(&body));
        let request = serde_json::json!({ "Id": library.item_id, "LibraryOptions": options });
        state
            .api
            .post_ignoring_answer(&caller, "/Library/VirtualFolders/LibraryOptions", &request)
            .await
    })
    .await
}

/// Runs an administrator's change to library `name`, then back to it.
async fn change(
    state: &WebState,
    caller: &Caller,
    headers: &HeaderMap,
    name: &str,
    change: impl Future<Output = Result<(), ApiFailure>>,
) -> Result<Response, PageError> {
    if user_data_change::is_cross_site(headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    dashboard_page::admin_shell(&state.api, caller).await?;
    change.await?;
    let back = format!(
        "dashboard/libraries/manage?name={}",
        libraries_page::encoded(name)
    );
    Ok(Redirect::to(&caller.base().web(&back)).into_response())
}
