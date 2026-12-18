//! The display settings (`/web/settings/display`), in a plain form: our
//! spoiler protection (ADR 0039); jellyfin-web's library page size, item
//! banner, Next Up settings (`DisplayChoices`) and theme songs and
//! videos (kept in the browser there; with the user's display
//! preferences here, as the server renders what they change); missing
//! episodes (the user's configuration). Below it the display language,
//! kept in the browser as jellyfin-web keeps it and in the cookie our
//! pages are rendered by (`local_fields::display_fields`), with the
//! screensaver's settings.

use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use foxden_model::generated::objects::UserDto;
use leptos::prelude::*;

use crate::app_shell::AppShell;
use crate::caller::Caller;
use crate::display_choices;
use crate::display_choices::DisplayChoices;
use crate::local_fields;
use crate::page_error::PageError;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::page_shell::Page;
use crate::posted_form::PostedForm;
use crate::settings_nav::SettingsNav;
use crate::settings_nav::SettingsPage;
use crate::settings_store::SettingsStore;
use crate::shell_data::Section;
use crate::shell_data::ShellData;
use crate::spoiler_protection;
use crate::theme_media;
use crate::theme_media::ThemeChoice;
use crate::translations::Translations;
use crate::user_data_change;
use crate::web_state::WebState;

/// `GET /web/settings/display`.
pub async fn show(State(state): State<WebState>, caller: Caller) -> Result<Response, PageError> {
    let shell = ShellData::load(&state.api, &caller)
        .await?
        .in_section(Section::Other);
    let text = caller.translations();
    let title = text.get("Settings");
    let language = local_fields::display_fields(&caller, &shell.user_id, text);
    let user: UserDto = state.api.get(&caller, "/Users/Me").await?;
    let choices = FormChoices {
        spoilers: shell.spoilers.enabled,
        theme: shell.theme,
        display: shell.display,
        missing_episodes: user
            .configuration
            .is_some_and(|configuration| configuration.display_missing_episodes),
    };
    let spoilers = shell.spoilers;
    let display = shell.display;
    let body = move || {
        view! {
            <AppShell shell=shell>
                <h1 class="page-title">{title}</h1>
                <SettingsNav current=SettingsPage::Display/>
                {display_form(choices, text)}
                {language}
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

/// What the form shows.
#[derive(Debug, Clone, Copy)]
struct FormChoices {
    spoilers: bool,
    theme: ThemeChoice,
    display: DisplayChoices,
    missing_episodes: bool,
}

/// The form, grouped as jellyfin-web groups it.
fn display_form(choices: FormChoices, text: Translations) -> impl IntoView + use<> {
    let FormChoices {
        spoilers,
        theme,
        display,
        missing_episodes,
    } = choices;
    let largest = display_choices::LARGEST.to_string();
    view! {
        <form class="settings-form" method="post" action="web/settings/display" data-in-place="">
            {toggle("spoilers", "FoxdenSpoilerProtection", "FoxdenSpoilerProtectionHelp", spoilers, text)}
            <h2 class="settings-heading">{text.get("HeaderLibraries")}</h2>
            <label class="settings-field">
                {text.get("LabelLibraryPageSize")}
                <input type="number" name="pagesize" min="0" max=largest.clone() step="1" required="" value=display.page_size.to_string()/>
                <span class="settings-hint">{text.get("LabelLibraryPageSizeHelp")}</span>
            </label>
            {toggle("themesongs", "ThemeSongs", "EnableThemeSongsHelp", theme.songs, text)}
            {toggle("themevideos", "ThemeVideos", "EnableThemeVideosHelp", theme.videos, text)}
            {toggle("missing", "DisplayMissingEpisodesWithinSeasons", "DisplayMissingEpisodesWithinSeasonsHelp", missing_episodes, text)}
            {toggle("squaremusic", "FoxdenSquareMusicCards", "FoxdenSquareMusicCardsHelp", display.square_music, text)}
            <h2 class="settings-heading">{text.get("NextUp")}</h2>
            <label class="settings-field">
                {text.get("LabelMaxDaysForNextUp")}
                <input type="number" name="nextupdays" min="0" max=largest step="1" required="" value=display.next_up_days.to_string()/>
                <span class="settings-hint">{text.get("LabelMaxDaysForNextUpHelp")}</span>
            </label>
            {toggle("rewatching", "EnableRewatchingNextUp", "EnableRewatchingNextUpHelp", display.rewatching, text)}
            {toggle("episodeimages", "UseEpisodeImagesInNextUp", "UseEpisodeImagesInNextUpHelp", display.episode_images, text)}
            <h2 class="settings-heading">{text.get("ItemDetails")}</h2>
            {toggle("banner", "EnableDetailsBanner", "EnableDetailsBannerHelp", display.details_banner, text)}
            <button class="button" type="submit" data-saved=text.get("SettingsSaved")>{text.get("Save")}</button>
        </form>
    }
}

/// A checkbox named `name` with its label and hint.
fn toggle(
    name: &'static str,
    label: &'static str,
    hint: &'static str,
    on: bool,
    text: Translations,
) -> impl IntoView + use<> {
    view! {
        <label class="settings-toggle">
            <input type="checkbox" name=name value="true" checked=on/>
            {text.get(label)}
        </label>
        <p class="settings-hint">{text.get(hint)}</p>
    }
}

/// The display choices a posted form asks for; a number the form should
/// not have sent keeps `current`'s.
fn display_of_form(form: &PostedForm, current: DisplayChoices) -> DisplayChoices {
    let number = |name: &str, current: u32| {
        form.value(name)
            .and_then(|value| value.trim().parse::<u32>().ok())
            .filter(|value| *value <= display_choices::LARGEST)
            .unwrap_or(current)
    };
    DisplayChoices {
        page_size: number("pagesize", current.page_size),
        details_banner: form.has("banner"),
        next_up_days: number("nextupdays", current.next_up_days),
        rewatching: form.has("rewatching"),
        episode_images: form.has("episodeimages"),
        square_music: form.has("squaremusic"),
    }
}

/// `POST /web/settings/display`: stores the spoiler protection, the
/// display choices and theme media in the display preferences, missing
/// episodes in the user's configuration.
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
    let mut store = SettingsStore::load(&state.api, &caller).await?;
    store.set_pref(
        spoiler_protection::PREF_KEY,
        form.has("spoilers").to_string(),
    );
    store.set_pref(theme_media::SONGS_KEY, form.has("themesongs").to_string());
    store.set_pref(theme_media::VIDEOS_KEY, form.has("themevideos").to_string());
    let current = DisplayChoices::from_prefs(|key| store.pref(key));
    for (key, value) in display_of_form(&form, current).to_prefs() {
        store.set_pref(key, value);
    }
    store.configuration.display_missing_episodes = form.has("missing");
    store.save_preferences(&state.api, &caller).await?;
    store.save_configuration(&state.api, &caller).await?;
    Ok(Redirect::to(&caller.base().web("settings/display")).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forms_set_the_display_choices_and_keep_odd_numbers() {
        let current = DisplayChoices::default();
        let form = PostedForm::parse("pagesize=0&nextupdays=30&rewatching=true&episodeimages=true");
        assert_eq!(
            display_of_form(&form, current),
            DisplayChoices {
                page_size: 0,
                details_banner: false,
                next_up_days: 30,
                rewatching: true,
                episode_images: true,
                square_music: false,
            }
        );
        let odd = PostedForm::parse("pagesize=5000&nextupdays=-1&banner=true&squaremusic=true");
        assert_eq!(display_of_form(&odd, current), current);
    }
}
