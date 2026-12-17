//! The home screen settings (`/web/settings/home`): which sections the
//! home page shows and in which order (`HomeLayout`, kept where
//! jellyfin-web keeps them), and our merged Continue Watching row; then,
//! in the user's configuration as jellyfin-web keeps them, hiding watched
//! items from the latest rows, the libraries' order (`OrderedViews`) and
//! where each shows (`MyMediaExcludes`, `LatestItemsExcludes`). A plain
//! form: ticks show sections and libraries, the lists' order is theirs;
//! the `SectionOrder` island lets the lists be reordered by dragging or
//! with the arrow buttons.

use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use foxden_model::JfGuid;
use foxden_model::generated::objects::BaseItemDto;
use foxden_model::generated::objects::BaseItemDtoQueryResult;
use foxden_model::generated::objects::UserConfiguration;
use leptos::prelude::*;

use crate::app_shell::AppShell;
use crate::caller::Caller;
use crate::home_layout::HomeLayout;
use crate::home_layout::HomeSection;
use crate::page_error::PageError;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::page_shell::Page;
use crate::section_order::SectionOrder;
use crate::settings_nav::SettingsNav;
use crate::settings_nav::SettingsPage;
use crate::settings_store::SettingsStore;
use crate::shell_data::Section;
use crate::shell_data::ShellData;
use crate::translations::Translations;
use crate::user_data_change;
use crate::web_state::WebState;

/// `GET /web/settings/home`.
pub async fn show(State(state): State<WebState>, caller: Caller) -> Result<Response, PageError> {
    let shell = ShellData::load(&state.api, &caller)
        .await?
        .in_section(Section::Other);
    let (store, views) = futures_util::join!(
        SettingsStore::load(&state.api, &caller),
        state
            .api
            .get::<BaseItemDtoQueryResult>(&caller, "/UserViews?includeHidden=true"),
    );
    let (store, views) = (store?, views?);
    let layout = HomeLayout::from_prefs(&store.preferences.custom_prefs);
    let libraries = LibraryChoices::new(&store.configuration, views.items);
    let text = caller.translations();
    let title = text.get("FoxdenHomeScreen");
    let spoilers = shell.spoilers;
    let display = shell.display;
    let body = move || {
        view! {
            <AppShell shell=shell>
                <h1 class="page-title">{text.get("Settings")}</h1>
                <SettingsNav current=SettingsPage::Home/>
                <SettingsForm layout=layout libraries=libraries text=text/>
            </AppShell>
        }
    };
    let page = Page {
        title,
        caller: &caller,
        options: &state.options,
        hydration: Hydration::Islands,
        spoilers,
        display,
    };
    Ok(page_shell::render(page, body))
}

/// The libraries in the user's order and where each shows.
#[derive(Debug, Clone)]
struct LibraryChoices {
    /// Each library's id, name, and whether it shows in My Media and in
    /// the other sections.
    rows: Vec<LibraryChoice>,
    hide_played_in_latest: bool,
}

#[derive(Debug, Clone)]
struct LibraryChoice {
    id: String,
    name: String,
    in_my_media: bool,
    in_latest: bool,
}

impl LibraryChoices {
    /// The choices of `configuration` for `views` (in the user's order).
    fn new(configuration: &UserConfiguration, views: Vec<BaseItemDto>) -> Self {
        let rows = views
            .into_iter()
            .map(|view| LibraryChoice {
                in_my_media: !configuration.my_media_excludes.contains(&view.id),
                in_latest: !configuration.latest_items_excludes.contains(&view.id),
                id: view.id.to_string(),
                name: view.name.unwrap_or_default(),
            })
            .collect();
        Self {
            rows,
            hide_played_in_latest: configuration.hide_played_in_latest,
        }
    }
}

/// The form: the shown sections in order, then the others; then the
/// libraries.
#[component]
fn SettingsForm(
    layout: HomeLayout,
    libraries: LibraryChoices,
    text: Translations,
) -> impl IntoView {
    let mut order = layout.sections.clone();
    for section in HomeSection::CHOICES {
        if !order.contains(&section) {
            order.push(section);
        }
    }
    let rows = order
        .into_iter()
        .map(|section| {
            let key = section.as_key();
            view! {
                <li class="section-choice" data-section=key>
                    <span class="drag-handle" aria-hidden="true"></span>
                    <label>
                        <input type="checkbox" name="show" value=key checked=layout.shows(section)/>
                        {text.get(section.label_key())}
                    </label>
                    <input type="hidden" name="order" value=key/>
                    <button class="icon-button" type="button" data-move="up" aria-label=text.get("Up")>"↑"</button>
                    <button class="icon-button" type="button" data-move="down" aria-label=text.get("Down")>"↓"</button>
                </li>
            }
        })
        .collect_view();
    view! {
        <form class="settings-form" method="post" action="web/settings/home">
            <p class="settings-hint">{text.get("FoxdenHomeSectionsHint")}</p>
            <ol class="section-order" id="home-section-order">{rows}</ol>
            <label class="settings-toggle">
                <input type="checkbox" name="merge" value="true" checked=layout.merged_resume/>
                {text.get("FoxdenMergeResumeNextUp")}
            </label>
            <label class="settings-toggle">
                <input type="checkbox" name="hideplayed" value="true" checked=libraries.hide_played_in_latest/>
                {text.get("HideWatchedContentFromLatestMedia")}
            </label>
            <h2 class="settings-heading">{text.get("HeaderLibraryOrder")}</h2>
            <ol class="section-order">{library_rows(libraries.rows, text)}</ol>
            <button class="button" type="submit">{text.get("Save")}</button>
            <SectionOrder/>
        </form>
    }
}

/// The libraries' rows: a name, then where it shows.
fn library_rows(rows: Vec<LibraryChoice>, text: Translations) -> impl IntoView + use<> {
    rows.into_iter()
        .map(|row| {
            view! {
                <li class="section-choice library-choice">
                    <span class="drag-handle" aria-hidden="true"></span>
                    <span class="library-choice-name">{row.name}</span>
                    <input type="hidden" name="library" value=row.id.clone()/>
                    <button class="icon-button" type="button" data-move="up" aria-label=text.get("Up")>"↑"</button>
                    <button class="icon-button" type="button" data-move="down" aria-label=text.get("Down")>"↓"</button>
                    <label class="library-choice-place">
                        <input type="checkbox" name="mymedia" value=row.id.clone() checked=row.in_my_media/>
                        {text.get("DisplayInMyMedia")}
                    </label>
                    <label class="library-choice-place">
                        <input type="checkbox" name="latest" value=row.id checked=row.in_latest/>
                        {text.get("DisplayInOtherHomeScreenSections")}
                    </label>
                </li>
            }
        })
        .collect_view()
}

/// `POST /web/settings/home`: stores the layout and the libraries'
/// choices, then the home page.
pub async fn save(
    State(state): State<WebState>,
    caller: Caller,
    headers: HeaderMap,
    body: String,
) -> Result<Response, PageError> {
    if user_data_change::is_cross_site(&headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let layout = layout_of_form(&body);
    let mut store = SettingsStore::load(&state.api, &caller).await?;
    for (key, value) in layout.to_prefs() {
        store.set_pref(&key, value);
    }
    apply_libraries(&mut store.configuration, &body);
    store.save_preferences(&state.api, &caller).await?;
    store.save_configuration(&state.api, &caller).await?;
    Ok(Redirect::to(&caller.base().web("")).into_response())
}

/// The libraries' order and places a posted form asks for into
/// `configuration`: a library left unticked is excluded there. A form
/// without libraries (none to list) changes only the latest rows' flag.
fn apply_libraries(configuration: &mut UserConfiguration, body: &str) {
    let mut order: Vec<JfGuid> = Vec::new();
    let mut my_media: Vec<JfGuid> = Vec::new();
    let mut latest: Vec<JfGuid> = Vec::new();
    let mut hide_played = false;
    for (name, value) in form_urlencoded::parse(body.as_bytes()) {
        if name == "hideplayed" {
            hide_played = value == "true";
            continue;
        }
        let Ok(id) = value.parse::<JfGuid>() else {
            continue;
        };
        match name.as_ref() {
            "library" if !order.contains(&id) => order.push(id),
            "mymedia" => my_media.push(id),
            "latest" => latest.push(id),
            _ => {}
        }
    }
    configuration.hide_played_in_latest = hide_played;
    if order.is_empty() {
        return;
    }
    configuration.my_media_excludes = order
        .iter()
        .filter(|id| !my_media.contains(id))
        .copied()
        .collect();
    configuration.latest_items_excludes = order
        .iter()
        .filter(|id| !latest.contains(id))
        .copied()
        .collect();
    configuration.ordered_views = order;
}

/// The layout a posted form asks for: the ticked sections in the list's
/// order.
fn layout_of_form(body: &str) -> HomeLayout {
    let mut order = Vec::new();
    let mut shown = Vec::new();
    let mut merged_resume = false;
    for (name, value) in form_urlencoded::parse(body.as_bytes()) {
        match (name.as_ref(), HomeSection::from_key(&value)) {
            ("order", Some(section)) => order.push(section),
            ("show", Some(section)) => shown.push(section),
            ("merge", _) => merged_resume = value == "true",
            _ => {}
        }
    }
    let mut sections = Vec::new();
    for section in order {
        if shown.contains(&section) && !sections.contains(&section) && section != HomeSection::None
        {
            sections.push(section);
        }
    }
    HomeLayout {
        sections,
        merged_resume,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forms_keep_the_ticked_sections_in_list_order() {
        let layout = layout_of_form(
            "show=resume&order=nextup&show=nextup&order=resume&order=latestmedia&order=bogus&merge=true",
        );
        assert_eq!(layout.sections, [HomeSection::NextUp, HomeSection::Resume]);
        assert!(layout.merged_resume);
        assert!(!layout_of_form("order=resume").merged_resume);
    }

    #[test]
    fn forms_order_the_libraries_and_exclude_the_unticked() {
        let first = "5f2e0c9f6b4b4cc2a1a87e1c5d0a3b11";
        let second = "0a1b2c3d4e5f60718293a4b5c6d7e8f9";
        let mut configuration = UserConfiguration::default();
        apply_libraries(
            &mut configuration,
            &format!(
                "library={second}&mymedia={second}&library={first}&latest={first}&hideplayed=true"
            ),
        );
        let ids = |ids: &[JfGuid]| ids.iter().map(ToString::to_string).collect::<Vec<String>>();
        assert_eq!(ids(&configuration.ordered_views), [second, first]);
        assert_eq!(ids(&configuration.my_media_excludes), [first]);
        assert_eq!(ids(&configuration.latest_items_excludes), [second]);
        assert!(configuration.hide_played_in_latest);
    }
}
