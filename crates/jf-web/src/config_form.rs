//! `ConfigForm`: a dashboard settings form over a configuration object
//! as the server answers it (`/System/Configuration`, a named
//! configuration), kept as JSON so that fields the form does not show
//! are sent back unchanged. Each field names its JSON key and how it is
//! edited, with jellyfin-web's label and help strings.

use leptos::prelude::*;
use serde_json::Value;

use crate::posted_form::PostedForm;
use crate::translations::Translations;

/// How a field is edited.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldKind {
    Text,
    /// A whole number; anything else keeps the stored value.
    Number,
    /// A checkbox.
    Flag,
    /// Values separated by commas, stored as a list of strings.
    List,
    /// A password: shown empty, changed only when one is typed.
    Secret,
    /// One of `choices`; stored as a boolean when the stored value is
    /// one ("true"/"false").
    Choice(Vec<Choice>),
}

/// One choice of a `Choice` field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub value: String,
    /// The label, already in the page's language.
    pub label: String,
}

/// One field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigField {
    /// The JSON key, also the form field's name.
    pub key: &'static str,
    pub label: &'static str,
    pub help: Option<&'static str>,
    pub kind: FieldKind,
}

impl ConfigField {
    pub fn new(key: &'static str, label: &'static str, kind: FieldKind) -> Self {
        Self {
            key,
            label,
            help: None,
            kind,
        }
    }

    /// The same with a help line.
    #[must_use]
    pub fn with_help(self, help: &'static str) -> Self {
        Self {
            help: Some(help),
            ..self
        }
    }
}

/// A titled group of fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigSection {
    pub title: &'static str,
    pub fields: Vec<ConfigField>,
}

/// The form for `sections` of `config`, posted to `action` in place.
pub fn render(
    sections: Vec<ConfigSection>,
    config: &Value,
    action: &'static str,
    text: Translations,
) -> impl IntoView + use<> {
    let sections = sections
        .into_iter()
        .map(|section| {
            let fields = section
                .fields
                .into_iter()
                .map(|field| {
                    let stored = config.get(field.key);
                    render_field(field, stored, text)
                })
                .collect_view();
            view! {
                <h2>{text.get(section.title)}</h2>
                {fields}
            }
        })
        .collect_view();
    view! {
        <form class="settings-form config-form" method="post" action=action data-in-place="">
            {sections}
            <button class="button" type="submit">{text.get("Save")}</button>
        </form>
    }
}

fn render_field(field: ConfigField, stored: Option<&Value>, text: Translations) -> AnyView {
    let help = field
        .help
        .map(|help| view! { <span class="settings-hint">{text.get(help)}</span> });
    let label = text.get(field.label);
    let key = field.key;
    match field.kind {
        FieldKind::Flag => {
            let on = stored.and_then(Value::as_bool).unwrap_or(false);
            view! {
                <label class="settings-toggle">
                    <input type="checkbox" name=key value="true" checked=on/>
                    {label}
                </label>
                {help}
            }
            .into_any()
        }
        FieldKind::Choice(choices) => {
            let current = stored.map(display_value).unwrap_or_default();
            let options = choices
                .into_iter()
                .map(|choice| {
                    let selected = choice.value == current;
                    view! { <option value=choice.value selected=selected>{choice.label}</option> }
                })
                .collect_view();
            view! {
                <label class="settings-field">
                    {label}
                    <select name=key>{options}</select>
                    {help}
                </label>
            }
            .into_any()
        }
        kind => {
            let (input_type, value) = match kind {
                FieldKind::Number => ("number", stored.map(display_value).unwrap_or_default()),
                FieldKind::Secret => ("password", String::new()),
                FieldKind::List => ("text", stored.map(list_value).unwrap_or_default()),
                _ => ("text", stored.map(display_value).unwrap_or_default()),
            };
            view! {
                <label class="settings-field">
                    {label}
                    <input class="text-field" type=input_type name=key value=value autocomplete="off"/>
                    {help}
                </label>
            }
            .into_any()
        }
    }
}

/// A stored value as a form shows it.
fn display_value(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// A stored list, comma separated (as jellyfin-web shows it).
fn list_value(value: &Value) -> String {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .map(display_value)
                .collect::<Vec<String>>()
                .join(", ")
        })
        .unwrap_or_default()
}

/// Writes the posted `form` into `config` for `sections`' fields.
pub fn apply(sections: &[ConfigSection], config: &mut Value, form: &PostedForm) {
    let Some(object) = config.as_object_mut() else {
        return;
    };
    for field in sections.iter().flat_map(|section| section.fields.iter()) {
        let stored = object.get(field.key);
        let posted = form.value(field.key);
        let new = match &field.kind {
            FieldKind::Flag => Some(Value::Bool(posted.is_some())),
            FieldKind::Text => posted.map(|text| Value::String(text.trim().to_owned())),
            FieldKind::Number => posted
                .and_then(|text| text.trim().parse::<i64>().ok())
                .map(Value::from),
            FieldKind::List => posted.map(|text| {
                let items: Vec<Value> = text
                    .split(',')
                    .map(str::trim)
                    .filter(|item| !item.is_empty())
                    .map(|item| Value::String(item.to_owned()))
                    .collect();
                Value::Array(items)
            }),
            FieldKind::Secret => posted
                .filter(|text| !text.is_empty())
                .map(|text| Value::String(text.to_owned())),
            FieldKind::Choice(choices) => posted
                .filter(|text| choices.iter().any(|choice| choice.value == *text))
                .map(|text| match (stored, text) {
                    (Some(Value::Bool(_)), "true") => Value::Bool(true),
                    (Some(Value::Bool(_)), "false") => Value::Bool(false),
                    _ => Value::String(text.to_owned()),
                }),
        };
        if let Some(new) = new {
            object.insert(field.key.to_owned(), new);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sections() -> Vec<ConfigSection> {
        let choice = |value: &str| Choice {
            value: value.to_owned(),
            label: value.to_owned(),
        };
        vec![ConfigSection {
            title: "General",
            fields: vec![
                ConfigField::new("ServerName", "LabelServerName", FieldKind::Text),
                ConfigField::new("Port", "LabelPort", FieldKind::Number),
                ConfigField::new("Quick", "QuickConnect", FieldKind::Flag),
                ConfigField::new("Subnets", "LabelLanNetworks", FieldKind::List),
                ConfigField::new("Password", "LabelPassword", FieldKind::Secret),
                ConfigField::new(
                    "Blacklist",
                    "Mode",
                    FieldKind::Choice(vec![choice("false"), choice("true")]),
                ),
            ],
        }]
    }

    #[test]
    fn posted_values_land_in_their_types_and_others_stay() {
        let mut config = serde_json::json!({
            "ServerName": "old", "Port": 8096, "Quick": true, "Subnets": [],
            "Password": "kept", "Blacklist": false, "Untouched": [1, 2],
        });
        let form = PostedForm::parse(
            "ServerName=+Den+&Port=nope&Subnets=10.0.0.0%2F8%2C+%2C192.168.0.0%2F16&Password=&Blacklist=true",
        );
        apply(&sections(), &mut config, &form);
        assert_eq!(
            config,
            serde_json::json!({
                "ServerName": "Den", "Port": 8096, "Quick": false,
                "Subnets": ["10.0.0.0/8", "192.168.0.0/16"], "Password": "kept",
                "Blacklist": true, "Untouched": [1, 2],
            }),
            "a bad number and an empty password keep theirs; an unticked box is off"
        );
    }

    #[test]
    fn lists_show_comma_separated() {
        assert_eq!(list_value(&serde_json::json!(["a", "b"])), "a, b");
        assert_eq!(display_value(&serde_json::json!(8096)), "8096");
    }
}
