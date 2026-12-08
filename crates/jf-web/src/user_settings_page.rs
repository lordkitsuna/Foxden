//! The playback and subtitle settings (`/web/settings/playback`,
//! `/web/settings/subtitles`): jellyfin-web 10.11.11's settings kept on
//! the server, each where it keeps it: languages, default tracks,
//! remembered choices, the next episode and subtitle mode in the user's
//! configuration; skip lengths and the "Up next" card in the
//! `usersettings` display preferences (`SettingsStore`), in plain forms;
//! below them the settings jellyfin-web keeps in the browser
//! (`local_fields`).

use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use jf_model::generated::enums::SubtitlePlaybackMode;
use jf_model::generated::objects::CultureDto;
use leptos::prelude::*;

use crate::app_shell::AppShell;
use crate::caller::Caller;
use crate::local_fields;
use crate::page_error::PageError;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::page_shell::Page;
use crate::settings_nav::SettingsNav;
use crate::settings_nav::SettingsPage;
use crate::settings_store;
use crate::settings_store::SettingsStore;
use crate::shell_data::Section;
use crate::shell_data::ShellData;
use crate::translations::Translations;
use crate::user_data_change;
use crate::web_state::WebState;

/// jellyfin-web's subtitle modes and their labels, in its order.
const SUBTITLE_MODES: [(SubtitlePlaybackMode, &str); 5] = [
    (SubtitlePlaybackMode::Default, "Default"),
    (SubtitlePlaybackMode::Smart, "Smart"),
    (SubtitlePlaybackMode::OnlyForced, "OnlyForcedSubtitles"),
    (SubtitlePlaybackMode::Always, "AlwaysPlaySubtitles"),
    (SubtitlePlaybackMode::None, "None"),
];

/// `GET /web/settings/playback`.
pub async fn show_playback(
    State(state): State<WebState>,
    caller: Caller,
) -> Result<Response, PageError> {
    show(&state, &caller, SettingsPage::Playback).await
}

/// `GET /web/settings/subtitles`.
pub async fn show_subtitles(
    State(state): State<WebState>,
    caller: Caller,
) -> Result<Response, PageError> {
    show(&state, &caller, SettingsPage::Subtitles).await
}

async fn show(
    state: &WebState,
    caller: &Caller,
    which: SettingsPage,
) -> Result<Response, PageError> {
    let (shell, store, cultures) = futures_util::join!(
        ShellData::load(&state.api, caller),
        SettingsStore::load(&state.api, caller),
        state
            .api
            .get::<Vec<CultureDto>>(caller, "/Localization/Cultures"),
    );
    let shell = shell?.in_section(Section::Other);
    let store = store?;
    let cultures = cultures?;
    let text = caller.translations();
    let title = text.get("Settings");
    let body = move || {
        let (form, local) = match which {
            SettingsPage::Subtitles => (
                subtitle_form(&store, &cultures, text).into_any(),
                local_fields::subtitle_fields(text).into_any(),
            ),
            _ => (
                playback_form(&store, &cultures, text).into_any(),
                local_fields::playback_fields(text).into_any(),
            ),
        };
        view! {
            <AppShell shell=shell>
                <h1 class="page-title">{title}</h1>
                <SettingsNav current=which/>
                {form}
                {local}
            </AppShell>
        }
    };
    let page = Page {
        title,
        caller,
        options: &state.options,
        hydration: Hydration::Islands,
    };
    Ok(page_shell::render(page, body))
}

fn playback_form(
    store: &SettingsStore,
    cultures: &[CultureDto],
    text: Translations,
) -> impl IntoView + use<> {
    let configuration = &store.configuration;
    let audio = configuration
        .audio_language_preference
        .clone()
        .unwrap_or_default();
    let check = |name: &'static str, label: &'static str, on: bool| {
        view! {
            <label class="settings-toggle">
                <input type="checkbox" name=name value="true" checked=on/>
                {text.get(label)}
            </label>
        }
    };
    view! {
        <form class="settings-form" method="post" action="web/settings/playback" data-in-place="">
            {language_select("audio", "LabelAudioLanguagePreference", &audio, cultures, text)}
            {check("default-audio", "LabelPlayDefaultAudioTrack", configuration.play_default_audio_track)}
            {check("remember-audio", "RememberAudioSelections", configuration.remember_audio_selections)}
            {check("remember-subtitles", "RememberSubtitleSelections", configuration.remember_subtitle_selections)}
            {check("next-episode", "PlayNextEpisodeAutomatically", configuration.enable_next_episode_auto_play)}
            {check("up-next", "EnableNextVideoInfoOverlay", store.up_next_card())}
            {skip_select("skip-forward", "LabelSkipForwardLength", store.skip_forward(), text)}
            {skip_select("skip-back", "LabelSkipBackLength", store.skip_back(), text)}
            <button class="button" type="submit">{text.get("Save")}</button>
        </form>
    }
}

fn subtitle_form(
    store: &SettingsStore,
    cultures: &[CultureDto],
    text: Translations,
) -> impl IntoView + use<> {
    let configuration = &store.configuration;
    let language = configuration
        .subtitle_language_preference
        .clone()
        .unwrap_or_default();
    let mode = configuration.subtitle_mode;
    let modes = SUBTITLE_MODES
        .iter()
        .map(|(value, label)| {
            view! { <option value=value.as_str() selected=*value == mode>{text.get(label)}</option> }
        })
        .collect_view();
    view! {
        <form class="settings-form" method="post" action="web/settings/subtitles" data-in-place="">
            {language_select("language", "LabelPreferredSubtitleLanguage", &language, cultures, text)}
            <label class="settings-field">
                {text.get("LabelSubtitlePlaybackMode")}
                <select name="mode">{modes}</select>
            </label>
            <button class="button" type="submit">{text.get("Save")}</button>
        </form>
    }
}

/// A language choice ("any" first), valued by three-letter codes as
/// jellyfin-web's `populateLanguages`.
fn language_select(
    name: &'static str,
    label: &'static str,
    current: &str,
    cultures: &[CultureDto],
    text: Translations,
) -> impl IntoView + use<> {
    let options: Vec<(String, String)> = cultures
        .iter()
        .filter_map(|culture| {
            let code = culture.three_letter_iso_language_name.clone()?;
            Some((code, culture.display_name.clone()))
        })
        .collect();
    let current = current.to_owned();
    view! {
        <label class="settings-field">
            {text.get(label)}
            <select name=name>
                <option value="" selected=current.is_empty()>{text.get("AnyLanguage")}</option>
                {options.into_iter().map(|(code, name)| {
                    let selected = code == current;
                    view! { <option value=code selected=selected>{name}</option> }
                }).collect_view()}
            </select>
        </label>
    }
}

/// A skip length choice (jellyfin-web's 5 to 30 s, valued in ms).
fn skip_select(
    name: &'static str,
    label: &'static str,
    current: u32,
    text: Translations,
) -> impl IntoView + use<> {
    view! {
        <label class="settings-field">
            {text.get(label)}
            <select name=name>
                {settings_store::SKIP_CHOICES.iter().map(|seconds| {
                    let value = (seconds * 1000).to_string();
                    view! { <option value=value selected=*seconds == current>{text.format("ValueSeconds", &seconds.to_string())}</option> }
                }).collect_view()}
            </select>
        </label>
    }
}

/// `POST /web/settings/playback`.
pub async fn save_playback(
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
    apply_playback(&mut store, &form);
    store.save_configuration(&state.api, &caller).await?;
    store.save_preferences(&state.api, &caller).await?;
    Ok(Redirect::to(&caller.base().web("settings/playback")).into_response())
}

/// `POST /web/settings/subtitles`.
pub async fn save_subtitles(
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
    let configuration = &mut store.configuration;
    configuration.subtitle_language_preference = form.text("language");
    if let Some(mode) = form.value("mode").and_then(|mode| mode.parse().ok()) {
        configuration.subtitle_mode = mode;
    }
    store.save_configuration(&state.api, &caller).await?;
    Ok(Redirect::to(&caller.base().web("settings/subtitles")).into_response())
}

/// The playback form's values into `store`.
fn apply_playback(store: &mut SettingsStore, form: &PostedForm) {
    let configuration = &mut store.configuration;
    configuration.audio_language_preference = form.text("audio");
    configuration.play_default_audio_track = form.has("default-audio");
    configuration.remember_audio_selections = form.has("remember-audio");
    configuration.remember_subtitle_selections = form.has("remember-subtitles");
    configuration.enable_next_episode_auto_play = form.has("next-episode");
    store.set_up_next_card(form.has("up-next"));
    for (field, key) in [
        ("skip-forward", "skipForwardLength"),
        ("skip-back", "skipBackLength"),
    ] {
        let chosen = form
            .value(field)
            .and_then(|value| value.parse::<u32>().ok())
            .filter(|milliseconds| settings_store::SKIP_CHOICES.contains(&(milliseconds / 1000)));
        if let Some(milliseconds) = chosen {
            store.set_pref(key, milliseconds.to_string());
        }
    }
}

/// A posted form's fields.
struct PostedForm {
    fields: Vec<(String, String)>,
}

impl PostedForm {
    fn parse(body: &str) -> Self {
        Self {
            fields: form_urlencoded::parse(body.as_bytes())
                .map(|(name, value)| (name.into_owned(), value.into_owned()))
                .collect(),
        }
    }

    fn value(&self, name: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(field, _)| field == name)
            .map(|(_, value)| value.as_str())
    }

    /// A ticked checkbox.
    fn has(&self, name: &str) -> bool {
        self.value(name).is_some()
    }

    /// A text value, none when empty.
    fn text(&self, name: &str) -> Option<String> {
        self.value(name)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jf_model::generated::objects::DisplayPreferencesDto;
    use jf_model::generated::objects::UserConfiguration;

    #[test]
    fn playback_forms_store_where_jellyfin_web_does() {
        let mut store = SettingsStore {
            configuration: UserConfiguration {
                play_default_audio_track: true,
                ..UserConfiguration::default()
            },
            preferences: DisplayPreferencesDto::default(),
        };
        let form = PostedForm::parse(
            "audio=fra&remember-audio=true&next-episode=true&skip-forward=15000&skip-back=99000",
        );
        apply_playback(&mut store, &form);
        let configuration = &store.configuration;
        assert_eq!(
            configuration.audio_language_preference.as_deref(),
            Some("fra")
        );
        assert!(!configuration.play_default_audio_track, "unticked");
        assert!(
            configuration.remember_audio_selections && configuration.enable_next_episode_auto_play
        );
        assert_eq!(store.pref("skipForwardLength"), Some("15000"));
        assert_eq!(
            store.pref("skipBackLength"),
            None,
            "not one of jellyfin-web's lengths"
        );
        assert_eq!(store.pref("enableNextVideoInfoOverlay"), Some("false"));
        assert!(!store.up_next_card());
    }
}
