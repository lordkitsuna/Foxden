//! The home screen settings (`/web/settings/home`): which sections the
//! home page shows and in which order (`HomeLayout`, kept where
//! jellyfin-web keeps them), and our merged Continue Watching row. A plain
//! form: ticks show sections, the list's order is theirs; the
//! `SectionOrder` island lets the list be reordered by dragging or with
//! the arrow buttons.

use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use foxden_model::generated::objects::DisplayPreferencesDto;
use leptos::prelude::*;

use crate::app_shell::AppShell;
use crate::caller::Caller;
use crate::home_layout;
use crate::home_layout::HomeLayout;
use crate::home_layout::HomeSection;
use crate::page_error::PageError;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::page_shell::Page;
use crate::section_order::SectionOrder;
use crate::settings_nav::SettingsNav;
use crate::settings_nav::SettingsPage;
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
    let preferences: DisplayPreferencesDto = state
        .api
        .get(&caller, home_layout::PREFERENCES_PATH)
        .await?;
    let layout = HomeLayout::from_prefs(&preferences.custom_prefs);
    let text = caller.translations();
    let title = text.get("FoxdenHomeScreen");
    let spoilers = shell.spoilers;
    let body = move || {
        view! {
            <AppShell shell=shell>
                <h1 class="page-title">{text.get("Settings")}</h1>
                <SettingsNav current=SettingsPage::Home/>
                <SettingsForm layout=layout text=text/>
            </AppShell>
        }
    };
    let page = Page {
        title,
        caller: &caller,
        options: &state.options,
        hydration: Hydration::Islands,
        spoilers,
    };
    Ok(page_shell::render(page, body))
}

/// The form: the shown sections in order, then the others.
#[component]
fn SettingsForm(layout: HomeLayout, text: Translations) -> impl IntoView {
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
            <button class="button" type="submit">{text.get("Save")}</button>
            <SectionOrder/>
        </form>
    }
}

/// `POST /web/settings/home`: stores the layout, then the home page.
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
    let path = home_layout::PREFERENCES_PATH;
    let mut preferences: DisplayPreferencesDto = state.api.get(&caller, path).await?;
    for (key, value) in layout.to_prefs() {
        preferences.custom_prefs.insert(key, Some(value));
    }
    state
        .api
        .post_ignoring_answer(&caller, path, &preferences)
        .await?;
    Ok(Redirect::to(&caller.base().web("")).into_response())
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
}
