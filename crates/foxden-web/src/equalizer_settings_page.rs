//! The equalizer settings (`/web/settings/equalizer`, P23.8p): the user's
//! profiles (`/foxden/Users/{userId}/EqualizerProfiles`), each with its
//! frequency response and bands; the one this device plays with, kept in
//! the browser (`equalizer_chain::ACTIVE_KEY`, through `LocalSettings`);
//! an import from AutoEQ's `ParametricEq.txt`, pasted or chosen as a
//! file, which the server reads; and deleting. Plain forms besides the
//! device's choice.

use std::fmt::Write;

use axum::extract::Multipart;
use axum::extract::Path;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use leptos::prelude::*;
use serde::Deserialize;
use serde::Serialize;
use serde_json::Value;

use crate::api_client::ApiFailure;
use crate::app_shell::AppShell;
use crate::caller::Caller;
use crate::equalizer_chain;
use crate::equalizer_chain::Band;
use crate::equalizer_chain::BandType;
use crate::equalizer_chain::Biquad;
use crate::local_fields;
use crate::page_error::PageError;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::page_shell::Page;
use crate::settings_nav::SettingsNav;
use crate::settings_nav::SettingsPage;
use crate::shell_data::Section;
use crate::shell_data::ShellData;
use crate::translations::Translations;
use crate::web_state::WebState;

/// The page's address below the web root.
const PAGE: &str = "settings/equalizer";
/// The largest file or text taken (AutoEQ's are under a kilobyte).
pub const MAX_UPLOAD_BYTES: usize = 64 * 1000;
/// The curve's rate, frequencies and size.
const CURVE_RATE: f64 = 48_000.0;
const CURVE_LOW: f64 = 20.0;
const CURVE_HIGH: f64 = 20_000.0;
const CURVE_WIDTH: f64 = 600.0;
const CURVE_HEIGHT: f64 = 160.0;
/// The decibels from the curve's middle to its top or bottom.
const CURVE_RANGE: f64 = 15.0;
const CURVE_POINTS: u32 = 150;
/// The import text's example.
const PLACEHOLDER: &str = "Preamp: -6.2 dB\nFilter 1: ON LSC Fc 105 Hz Gain 5.5 dB Q 0.70";

/// A profile, as the server lists it.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct StoredProfile {
    id: String,
    name: String,
    #[serde(default)]
    preamp: f64,
    #[serde(default)]
    filters: Vec<Band>,
}

/// An import to send.
#[derive(Debug, Serialize)]
#[serde(rename_all = "PascalCase")]
struct ImportRequest<'a> {
    name: &'a str,
    text: &'a str,
}

/// The import form's values, kept when the server refuses them.
#[derive(Debug, Clone, Default)]
struct ImportDraft {
    name: String,
    text: String,
    problems: Vec<String>,
}

/// `GET /web/settings/equalizer`.
pub async fn show(State(state): State<WebState>, caller: Caller) -> Result<Response, PageError> {
    render(&state, &caller, ImportDraft::default()).await
}

async fn render(
    state: &WebState,
    caller: &Caller,
    draft: ImportDraft,
) -> Result<Response, PageError> {
    let shell = ShellData::load(&state.api, caller)
        .await?
        .in_section(Section::Other);
    let path = profiles_path(&shell.user_id);
    let profiles = match state.api.get::<Vec<StoredProfile>>(caller, &path).await {
        Ok(profiles) => Some(profiles),
        Err(ApiFailure::Status(StatusCode::NOT_FOUND)) => None,
        Err(failure) => return Err(failure.into()),
    };
    let spoilers = shell.spoilers;
    let display = shell.display;
    let text = caller.translations();
    let title = text.get("Settings");
    let user_id = shell.user_id.clone();
    let content = match profiles {
        Some(profiles) => content(&user_id, &profiles, draft, text).into_any(),
        None => view! { <p class="settings-hint">{text.get("FoxdenEqualizerUnavailable")}</p> }
            .into_any(),
    };
    let body = move || {
        view! {
            <AppShell shell=shell>
                <h1 class="page-title">{title}</h1>
                <SettingsNav current=SettingsPage::Equalizer/>
                <p class="settings-hint">{text.get("FoxdenEqualizerIntro")}</p>
                {content}
            </AppShell>
        }
    };
    let page = Page {
        title,
        caller,
        options: &state.options,
        hydration: Hydration::Islands,
        spoilers,
        display,
    };
    Ok(page_shell::render(page, body))
}

/// The device's choice, the profiles and the import form.
fn content(
    user_id: &str,
    profiles: &[StoredProfile],
    draft: ImportDraft,
    text: Translations,
) -> impl IntoView + use<> {
    let mut choices = Vec::new();
    for profile in profiles {
        choices.push(view! { <option value=profile.id.clone()>{profile.name.clone()}</option> });
    }
    let key = format!("{user_id}-{}", equalizer_chain::ACTIVE_KEY);
    let device = local_fields::local_section(
        text,
        view! {
            <label class="settings-field">
                {text.get("FoxdenEqualizerActive")}
                <select data-key=key>
                    <option value="">{text.get("Off")}</option>
                    {choices}
                </select>
            </label>
        },
    );
    let list = if profiles.is_empty() {
        view! { <p class="settings-hint">{text.get("FoxdenEqualizerNone")}</p> }.into_any()
    } else {
        profiles
            .iter()
            .map(|profile| profile_card(profile, text))
            .collect_view()
            .into_any()
    };
    view! {
        {device}
        <section class="equalizer-profiles">{list}</section>
        {import_form(draft, text)}
    }
}

/// A profile: its name, curve, preamp, bands and a delete button.
fn profile_card(profile: &StoredProfile, text: Translations) -> impl IntoView + use<> {
    let delete = format!("web/{PAGE}/{}/delete", profile.id);
    let preamp = text.format("FoxdenEqualizerPreamp", &format_number(profile.preamp));
    let rows = profile
        .filters
        .iter()
        .map(|band| {
            view! {
                <tr>
                    <td>{text.get(band_label(band.r#type))}</td>
                    <td>{format_number(band.frequency)}</td>
                    <td>{format_number(band.gain)}</td>
                    <td>{format_number(band.q)}</td>
                </tr>
            }
        })
        .collect_view();
    view! {
        <article class="equalizer-profile">
            <h2>{profile.name.clone()}</h2>
            <svg class="equalizer-curve" viewBox=format!("0 0 {CURVE_WIDTH} {CURVE_HEIGHT}") preserveAspectRatio="none" role="img" aria-label=text.get("FoxdenEqualizerCurve")>
                <line class="equalizer-zero" x1="0" x2=CURVE_WIDTH.to_string() y1=(CURVE_HEIGHT / 2.0).to_string() y2=(CURVE_HEIGHT / 2.0).to_string()/>
                <path d=curve_path(profile)/>
            </svg>
            <p class="settings-hint">{preamp}</p>
            <details>
                <summary>{text.get("FoxdenEqualizerBands")}</summary>
                <table class="equalizer-bands">
                    <thead>
                        <tr>
                            <th>{text.get("FoxdenEqualizerType")}</th>
                            <th>{text.get("FoxdenEqualizerFrequency")}</th>
                            <th>{text.get("FoxdenEqualizerGain")}</th>
                            <th>"Q"</th>
                        </tr>
                    </thead>
                    <tbody>{rows}</tbody>
                </table>
            </details>
            <form method="post" action=delete>
                <button class="button secondary" type="submit">{text.get("Delete")}</button>
            </form>
        </article>
    }
}

/// The import form, with the server's reasons when it refused the last.
fn import_form(draft: ImportDraft, text: Translations) -> impl IntoView + use<> {
    let action = format!("web/{PAGE}/import");
    let problems = draft
        .problems
        .into_iter()
        .map(|problem| view! { <p class="settings-hint" role="alert">{problem}</p> })
        .collect_view();
    view! {
        <form class="settings-form" method="post" action=action enctype="multipart/form-data">
            <h2>{text.get("FoxdenEqualizerImport")}</h2>
            <p class="settings-hint">{text.get("FoxdenEqualizerImportHelp")}</p>
            {problems}
            <label class="settings-field">
                {text.get("LabelName")}
                <input class="text-field" type="text" name="name" maxlength="100" required="" value=draft.name/>
            </label>
            <label class="settings-field">
                {text.get("FoxdenEqualizerFilters")}
                <textarea class="text-field code-field" name="text" rows="8" spellcheck="false" placeholder=PLACEHOLDER>{draft.text}</textarea>
            </label>
            <label class="settings-field">
                {text.get("FoxdenEqualizerFile")}
                <input type="file" name="file" accept=".txt,text/plain"/>
            </label>
            <button class="button" type="submit">{text.get("FoxdenEqualizerImportButton")}</button>
        </form>
    }
}

/// `POST /web/settings/equalizer/import`: the file if one was chosen,
/// else the pasted text.
pub async fn import(
    State(state): State<WebState>,
    caller: Caller,
    mut multipart: Multipart,
) -> Result<Response, PageError> {
    let mut draft = ImportDraft::default();
    let mut file = String::new();
    // A form past the body limit fails part way: said, not imported from
    // what was read before.
    let mut unread = false;
    loop {
        let field = match multipart.next_field().await {
            Ok(Some(field)) => field,
            Ok(None) => break,
            Err(_) => {
                unread = true;
                break;
            }
        };
        let name = field.name().unwrap_or_default().to_owned();
        let Ok(bytes) = field.bytes().await else {
            unread = true;
            break;
        };
        let value = String::from_utf8_lossy(&bytes).into_owned();
        match name.as_str() {
            "name" => draft.name = value,
            "text" => draft.text = value,
            "file" => file = value,
            _ => {}
        }
    }
    if unread {
        let text = caller.translations();
        draft.problems = vec![text.get("FoxdenEqualizerImportUnread").to_owned()];
        return render(&state, &caller, draft).await;
    }
    if !file.trim().is_empty() {
        draft.text = file;
    }
    let shell = ShellData::load(&state.api, &caller).await?;
    let path = format!("{}/Import", profiles_path(&shell.user_id));
    let request = ImportRequest {
        name: &draft.name,
        text: &draft.text,
    };
    match state
        .api
        .post_or_problems::<_, Value>(&caller, &path, &request)
        .await?
    {
        Ok(_) => Ok(Redirect::to(&caller.base().web(PAGE)).into_response()),
        Err(problems) => {
            draft.problems = problems;
            render(&state, &caller, draft).await
        }
    }
}

/// `POST /web/settings/equalizer/{id}/delete`.
pub async fn delete(
    State(state): State<WebState>,
    caller: Caller,
    Path(id): Path<String>,
) -> Result<Response, PageError> {
    let shell = ShellData::load(&state.api, &caller).await?;
    let path = format!("{}/{id}", profiles_path(&shell.user_id));
    match state.api.delete(&caller, &path).await {
        Ok(()) | Err(ApiFailure::Status(StatusCode::NOT_FOUND)) => {}
        Err(failure) => return Err(failure.into()),
    }
    Ok(Redirect::to(&caller.base().web(PAGE)).into_response())
}

fn profiles_path(user_id: &str) -> String {
    format!("/foxden/Users/{user_id}/EqualizerProfiles")
}

fn band_label(kind: BandType) -> &'static str {
    match kind {
        BandType::Peak => "FoxdenEqualizerPeak",
        BandType::LowShelf => "FoxdenEqualizerLowShelf",
        BandType::HighShelf => "FoxdenEqualizerHighShelf",
        BandType::LowPass => "FoxdenEqualizerLowPass",
        BandType::HighPass => "FoxdenEqualizerHighPass",
    }
}

/// A number as AutoEQ writes it: up to two decimals, no trailing zeros.
fn format_number(value: f64) -> String {
    let written = format!("{value:.2}");
    let trimmed = written.trim_end_matches('0').trim_end_matches('.');
    if trimmed == "-0" {
        "0".to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// The profile's response, preamp included, from 20 Hz to 20 kHz on a
/// logarithmic axis, as an SVG path (±15 dB, clipped).
fn curve_path(profile: &StoredProfile) -> String {
    let biquads: Vec<Biquad> = profile
        .filters
        .iter()
        .filter_map(|band| Biquad::for_band(band, CURVE_RATE))
        .collect();
    let span = (CURVE_HIGH / CURVE_LOW).ln();
    let mut path = String::new();
    for point in 0..=CURVE_POINTS {
        let fraction = f64::from(point) / f64::from(CURVE_POINTS);
        let frequency = CURVE_LOW * (fraction * span).exp();
        let mut decibels = profile.preamp;
        for biquad in &biquads {
            decibels += biquad.response_decibels(frequency, CURVE_RATE);
        }
        let clipped = decibels.clamp(-CURVE_RANGE, CURVE_RANGE);
        let x = fraction * CURVE_WIDTH;
        let y = CURVE_HEIGHT / 2.0 - clipped / CURVE_RANGE * (CURVE_HEIGHT / 2.0);
        let command = if point == 0 { 'M' } else { 'L' };
        write!(path, "{command}{x:.1} {y:.1} ").expect("writing to a String");
    }
    path.trim_end().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_written_short() {
        assert_eq!(format_number(105.0), "105");
        assert_eq!(format_number(-6.2), "-6.2");
        assert_eq!(format_number(0.707), "0.71");
        assert_eq!(format_number(-0.001), "0");
    }

    #[test]
    fn a_flat_profile_draws_its_preamp() {
        let profile = StoredProfile {
            id: String::new(),
            name: String::new(),
            preamp: -7.5,
            filters: Vec::new(),
        };
        let path = curve_path(&profile);
        assert!(path.starts_with("M0.0 120.0 L"), "{path}");
        assert!(path.ends_with("600.0 120.0"), "{path}");
    }
}
