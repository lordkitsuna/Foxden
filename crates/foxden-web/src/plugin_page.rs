//! A plugin's settings (`/web/dashboard/plugins/{id}`, ADR 0061): a form
//! drawn from the settings schema the plugin registered, filled from
//! `/Plugins/{id}/Configuration` and saved there. A secret is never
//! shown, and kept when left empty; a refused save keeps what was typed
//! (answers to a save are not stored by the browser). The server checks
//! every value against the schema.

use axum::extract::Path;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::HeaderValue;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::IntoResponse;
use axum::response::Response;
use leptos::prelude::*;
use serde::Deserialize;
use serde_json::Map;
use serde_json::Value;

use crate::api_client::ApiFailure;
use crate::caller::Caller;
use crate::dashboard_nav::DashboardPage;
use crate::dashboard_page;
use crate::page_error::PageError;
use crate::plugins_page::RegisteredPlugin;
use crate::posted_form::PostedForm;
use crate::translations::Translations;
use crate::user_data_change;
use crate::web_state::WebState;

/// One setting of the schema (as `foxden_core::Setting` writes it).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Setting {
    name: String,
    #[serde(rename = "Type")]
    kind: String,
    label: Option<String>,
    description: Option<String>,
    #[serde(default)]
    choices: Vec<String>,
    minimum: Option<f64>,
    maximum: Option<f64>,
    max_length: Option<usize>,
    #[serde(default)]
    secret: bool,
    #[serde(default)]
    multiline: bool,
}

/// What the page reports above the form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Notice {
    Saved,
    Refused,
}

/// `GET /web/dashboard/plugins/{id}`.
pub async fn show(
    State(state): State<WebState>,
    Path(id): Path<String>,
    caller: Caller,
) -> Result<Response, PageError> {
    if !user_data_change::is_item_id(&id) {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    }
    let configuration: Value = state
        .api
        .get(&caller, &format!("/Plugins/{id}/Configuration"))
        .await?;
    render(&state, &caller, &id, configuration, None).await
}

/// The page, the form holding `values`.
async fn render(
    state: &WebState,
    caller: &Caller,
    id: &str,
    values: Value,
    notice: Option<Notice>,
) -> Result<Response, PageError> {
    let shell = dashboard_page::admin_shell(&state.api, caller).await?;
    let mut plugin: RegisteredPlugin = state
        .api
        .get(caller, &format!("/foxden/Plugins/{id}"))
        .await?;
    let schema = std::mem::take(&mut plugin.settings);
    let settings: Vec<Setting> = serde_json::from_value(schema).unwrap_or_default();
    let text = caller.translations();
    let action = format!("web/dashboard/plugins/{id}");
    let title = plugin.name.clone();
    let content = move || {
        let notice = notice.map(|notice| match notice {
            Notice::Saved => {
                view! { <p class="settings-hint" role="status">{text.get("SettingsSaved")}</p> }
                    .into_any()
            }
            Notice::Refused => {
                view! { <p class="settings-hint" role="alert">{text.get("FoxdenPluginRefused")}</p> }
                    .into_any()
            }
        });
        let mut fields = Vec::new();
        for setting in settings {
            let stored = values.get(&setting.name).cloned().unwrap_or(Value::Null);
            fields.push(field(setting, &stored, text));
        }
        view! {
            <p class="settings-hint">{plugin.description}</p>
            {notice}
            <form class="settings-form config-form" method="post" action=action data-in-place="">
                {fields}
                <button class="button" type="submit" data-saved=text.get("SettingsSaved")>{text.get("Save")}</button>
            </form>
            <p><a href="web/dashboard/plugins">{text.get("TabPlugins")}</a></p>
        }
    };
    Ok(dashboard_page::render_page(
        state,
        caller,
        shell,
        &title,
        DashboardPage::Plugins,
        content,
    ))
}

/// The hint under a setting's field.
fn hint_view(setting: &Setting, text: Translations) -> Option<impl IntoView + use<>> {
    let mut hints = Vec::new();
    if let Some(description) = &setting.description {
        hints.push(description.clone());
    }
    if setting.secret {
        hints.push(text.get("FoxdenSecretKept").to_owned());
    }
    if setting.kind == "StringList" {
        hints.push(text.get("FoxdenOneEntryPerLine").to_owned());
    }
    if matches!(setting.kind.as_str(), "Integer" | "Number") {
        let low = setting
            .minimum
            .map(|minimum| minimum.to_string())
            .unwrap_or_default();
        let high = setting
            .maximum
            .map(|maximum| maximum.to_string())
            .unwrap_or_default();
        if setting.minimum.is_some() || setting.maximum.is_some() {
            hints.push(text.format("FoxdenRange", &format!("{low} – {high}")));
        }
        hints.push(text.get("FoxdenEmptyIsDefault").to_owned());
    }
    (!hints.is_empty()).then(|| view! { <span class="settings-hint">{hints.join(" ")}</span> })
}

/// One setting's field showing `stored` (a secret never), with a hidden
/// `shown` naming it, so a save changes only the settings the form drew.
fn field(setting: Setting, stored: &Value, text: Translations) -> AnyView {
    let label = setting
        .label
        .clone()
        .unwrap_or_else(|| setting.name.clone());
    let hint = hint_view(&setting, text);
    let marker = view! { <input type="hidden" name="shown" value=setting.name.clone()/> };
    let name = setting.name.clone();
    let several_lines = setting.kind == "StringList" || setting.multiline;
    let field = if setting.secret {
        input(setting, stored, label, hint)
    } else if setting.kind == "Boolean" {
        let on = stored.as_bool().unwrap_or(false);
        view! {
            <label class="settings-toggle">
                <input type="checkbox" name=name value="true" checked=on/>
                {label}
            </label>
            {hint}
        }
        .into_any()
    } else if !setting.choices.is_empty() {
        choice_field(setting, stored, label, hint)
    } else if several_lines {
        let value = display_value(stored);
        let longest = setting.max_length.map(|longest| longest.to_string());
        view! {
            <label class="settings-field">
                {label}
                <textarea class="text-field" name=name rows="4" maxlength=longest>{value}</textarea>
                {hint}
            </label>
        }
        .into_any()
    } else {
        input(setting, stored, label, hint)
    };
    view! { {marker}{field} }.into_any()
}

/// A `String` with choices.
fn choice_field(
    setting: Setting,
    stored: &Value,
    label: String,
    hint: Option<impl IntoView + 'static>,
) -> AnyView {
    let current = stored.as_str().unwrap_or_default().to_owned();
    let mut options = Vec::new();
    for choice in setting.choices {
        let selected = choice == current;
        let shown_choice = choice.clone();
        options.push(view! { <option value=choice selected=selected>{shown_choice}</option> });
    }
    view! {
        <label class="settings-field">{label}<select name=setting.name>{options}</select>{hint}</label>
    }
    .into_any()
}

/// A one-line field: a secret (shown empty), a number (as text, so a
/// refused entry comes back as typed) or text.
fn input(
    setting: Setting,
    stored: &Value,
    label: String,
    hint: Option<impl IntoView + 'static>,
) -> AnyView {
    let numeric = matches!(setting.kind.as_str(), "Integer" | "Number");
    let (kind, value) = if setting.secret {
        ("password", String::new())
    } else {
        ("text", display_value(stored))
    };
    let mode = numeric.then(|| {
        if setting.kind == "Integer" {
            "numeric"
        } else {
            "decimal"
        }
    });
    let longest = setting.max_length.map(|longest| longest.to_string());
    let complete = if setting.secret {
        "new-password"
    } else {
        "off"
    };
    view! {
        <label class="settings-field">
            {label}
            <input class="text-field" type=kind name=setting.name value=value inputmode=mode
                maxlength=longest autocomplete=complete/>
            {hint}
        </label>
    }
    .into_any()
}

/// A value as a field shows it (a list one entry per line).
fn display_value(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        Value::Array(entries) => {
            let mut lines = Vec::new();
            for entry in entries {
                lines.push(display_value(entry));
            }
            lines.join("\n")
        }
        other => other.to_string(),
    }
}

/// The largest whole number kept exactly (2^53).
const MAX_WHOLE: f64 = 9_007_199_254_740_992.0;

/// `raw` as an `Integer` setting's value: a whole number (`4`, `4.0`,
/// `1e1`) as one; anything else as text, which the server refuses.
fn integer_value(raw: &str) -> Value {
    match raw.trim().parse::<f64>() {
        Ok(number) if number.fract() == 0.0 && number.abs() <= MAX_WHOLE => {
            #[expect(clippy::cast_possible_truncation, reason = "whole and within 2^53")]
            let whole = number as i64;
            Value::from(whole)
        }
        _ => Value::String(raw.to_owned()),
    }
}

/// The configuration `form` asks for: the posted value of each setting
/// the form drew (`shown`; others keep `stored`), a number when it reads
/// as one (text otherwise, which the server refuses), an emptied number
/// left out (its default), an empty secret kept from `stored`.
fn posted_values(settings: &[Setting], form: &PostedForm, stored: &Value) -> Map<String, Value> {
    let mut values = Map::new();
    let drawn: Vec<&str> = form.values("shown").collect();
    for setting in settings {
        let name = &setting.name;
        let kept = stored.get(name).cloned();
        if !drawn.contains(&name.as_str()) {
            if let Some(kept) = kept {
                values.insert(name.clone(), kept);
            }
            continue;
        }
        let raw = form.value(name).unwrap_or_default();
        let value = match setting.kind.as_str() {
            "Boolean" => Value::Bool(form.has(name)),
            "Integer" | "Number" if raw.trim().is_empty() => continue,
            "Integer" => integer_value(raw),
            "Number" => match raw.trim().parse::<f64>() {
                Ok(number) if number.is_finite() => Value::from(number),
                _ => Value::String(raw.to_owned()),
            },
            "StringList" => {
                let mut entries = Vec::new();
                for line in raw.lines() {
                    if !line.trim().is_empty() {
                        entries.push(Value::String(line.to_owned()));
                    }
                }
                Value::Array(entries)
            }
            _ if setting.secret && raw.is_empty() => {
                kept.unwrap_or_else(|| Value::String(String::new()))
            }
            _ => Value::String(raw.to_owned()),
        };
        values.insert(name.clone(), value);
    }
    values
}

/// `POST /web/dashboard/plugins/{id}`: saves the form; answered with the
/// page (a notice above it; 422 and the form kept when refused).
pub async fn save(
    State(state): State<WebState>,
    Path(id): Path<String>,
    caller: Caller,
    headers: HeaderMap,
    body: String,
) -> Result<Response, PageError> {
    if user_data_change::is_cross_site(&headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    if !user_data_change::is_item_id(&id) {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    }
    dashboard_page::admin_shell(&state.api, &caller).await?;
    let plugin: RegisteredPlugin = state
        .api
        .get(&caller, &format!("/foxden/Plugins/{id}"))
        .await?;
    let settings: Vec<Setting> = serde_json::from_value(plugin.settings).unwrap_or_default();
    let path = format!("/Plugins/{id}/Configuration");
    let stored: Value = state.api.get(&caller, &path).await?;
    let values = Value::Object(posted_values(&settings, &PostedForm::parse(&body), &stored));
    let mut response = match state
        .api
        .post_ignoring_answer(&caller, &path, &values)
        .await
    {
        Ok(()) => {
            let saved: Value = state.api.get(&caller, &path).await?;
            render(&state, &caller, &id, saved, Some(Notice::Saved)).await?
        }
        Err(ApiFailure::Status(StatusCode::BAD_REQUEST)) => {
            let mut response = render(&state, &caller, &id, values, Some(Notice::Refused)).await?;
            *response.status_mut() = StatusCode::UNPROCESSABLE_ENTITY;
            response
        }
        Err(failure) => return Err(failure.into()),
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn settings() -> Vec<Setting> {
        serde_json::from_value(json!([
            {"Name": "Count", "Type": "Integer"},
            {"Name": "Ratio", "Type": "Number"},
            {"Name": "On", "Type": "Boolean"},
            {"Name": "Rooms", "Type": "StringList"},
            {"Name": "Token", "Type": "String", "Secret": true},
            {"Name": "Added", "Type": "String"},
        ]))
        .expect("settings")
    }

    #[test]
    fn posted_values_read_as_their_settings() {
        let drawn = "shown=Count&shown=Ratio&shown=On&shown=Rooms&shown=Token";
        let form = PostedForm::parse(&format!(
            "{drawn}&Count=4.0&Ratio=+1.5+&Rooms=a%0D%0A%0D%0Ab&Token="
        ));
        let stored = json!({"Token": "kept", "Added": "old", "On": true});
        let values = Value::Object(posted_values(&settings(), &form, &stored));
        assert_eq!(
            values,
            json!({"Count": 4, "Ratio": 1.5, "On": false, "Rooms": ["a", "b"], "Token": "kept", "Added": "old"}),
            "4.0 is whole; an unticked box is false; a setting not drawn keeps its value"
        );
        let form = PostedForm::parse("shown=Count&shown=Ratio&Count=abc&Ratio=");
        let values = posted_values(&settings(), &form, &json!({}));
        assert_eq!(
            values.get("Count"),
            Some(&json!("abc")),
            "refused by the server, kept as typed"
        );
        assert!(!values.contains_key("Ratio"), "emptied: its default");
    }
}
