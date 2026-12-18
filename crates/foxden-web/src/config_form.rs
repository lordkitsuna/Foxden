//! `ConfigForm`: a dashboard settings form over a configuration object
//! as the server answers it (`/System/Configuration`, a named
//! configuration), kept as JSON so that fields the form does not show
//! are sent back unchanged. Each field names its JSON key and how it is
//! edited, with jellyfin-web's label and help strings.

use chrono::NaiveDate;
use leptos::prelude::*;
use serde_json::Value;

use crate::posted_form::PostedForm;
use crate::rich_text::RichText;
use crate::translations::Translations;

/// How a field is edited.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldKind {
    Text,
    /// A whole number; anything else keeps the stored value.
    Number,
    /// A number with decimals; anything else keeps the stored value.
    Decimal,
    /// A checkbox.
    Flag,
    /// Values separated by commas, stored as a list of strings.
    List,
    /// Whole numbers above zero separated by commas, stored as a list of
    /// numbers; empty keeps the stored list.
    NumberList,
    /// Text over several lines.
    Paragraph,
    /// One value per line, stored as a list of strings.
    Lines,
    /// One name per line, stored as a list of `{"Name": ...}` objects
    /// (the DTOs' name and id pairs; ids of names kept are kept).
    NamedLines,
    /// A whole number; empty stores none.
    OptionalNumber,
    /// A number with decimals; empty stores none.
    OptionalDecimal,
    /// A day, stored as an ISO 8601 date and time: the stored time is
    /// kept while the day is the same, midnight UTC otherwise; empty
    /// stores none (jellyfin-web's `getDateValue`).
    Date,
    /// A password: shown empty, changed only when one is typed.
    Secret,
    /// A bit rate shown in Mbit/s, stored in bit/s (0 or empty: none).
    Megabits,
    /// One of `choices`; stored as a boolean when the stored value is
    /// one ("true"/"false"), as a number when it is a number or none and
    /// the choice is one, as none for an empty choice.
    Choice(Vec<Choice>),
    /// Any of `choices`, ticked; stored as a list of their values.
    Checkboxes(Vec<Choice>),
    /// Any of `choices`, ticked unless listed; stored as a list of the
    /// unticked ones' values (Jellyfin's `Disabled...` lists), keeping
    /// listed values that are no choice.
    Unticked(Vec<Choice>),
}

/// Which choices of a checkbox list are ticked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ticked {
    /// Those the stored list holds.
    Listed,
    /// Those it does not.
    Unlisted,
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
    action: &str,
    text: Translations,
) -> impl IntoView + use<> {
    let fields = fields_view(sections, config, text);
    view! {
        <form class="settings-form config-form" method="post" action=action.to_owned() data-in-place="">
            {fields}
            <button class="button" type="submit" data-saved=text.get("SettingsSaved")>{text.get("Save")}</button>
        </form>
    }
}

/// The fields of `sections` of `config`, for a form of the page's own.
pub fn fields_view(
    sections: Vec<ConfigSection>,
    config: &Value,
    text: Translations,
) -> impl IntoView + use<> {
    sections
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
        .collect_view()
}

fn render_field(field: ConfigField, stored: Option<&Value>, text: Translations) -> AnyView {
    let help = field
        .help
        .map(|help| view! { <span class="settings-hint"><RichText text=text.get(help)/></span> });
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
        FieldKind::Checkboxes(choices) => {
            checkboxes_field(key, label, choices, stored, Ticked::Listed, help)
        }
        FieldKind::Unticked(choices) => {
            checkboxes_field(key, label, choices, stored, Ticked::Unlisted, help)
        }
        FieldKind::Choice(choices) => choice_field(key, label, choices, stored, help),
        FieldKind::Paragraph | FieldKind::Lines | FieldKind::NamedLines => {
            let value = match field.kind {
                FieldKind::Lines => stored.map(lines_value).unwrap_or_default(),
                FieldKind::NamedLines => stored.map(named_lines_value).unwrap_or_default(),
                _ => stored.map(display_value).unwrap_or_default(),
            };
            view! {
                <label class="settings-field">
                    {label}
                    <textarea class="text-field" name=key rows="4">{value}</textarea>
                    {help}
                </label>
            }
            .into_any()
        }
        kind => {
            let (input_type, value) = match kind {
                FieldKind::Number | FieldKind::OptionalNumber => {
                    ("number", stored.map(display_value).unwrap_or_default())
                }
                FieldKind::Decimal | FieldKind::OptionalDecimal => {
                    ("text", stored.map(display_value).unwrap_or_default())
                }
                FieldKind::Date => ("date", stored.map(day_value).unwrap_or_default()),
                FieldKind::Megabits => ("number", stored.map(megabits_value).unwrap_or_default()),
                FieldKind::Secret => ("password", String::new()),
                FieldKind::List | FieldKind::NumberList => {
                    ("text", stored.map(list_value).unwrap_or_default())
                }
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

/// A `Checkboxes` field.
fn checkboxes_field(
    key: &'static str,
    label: &'static str,
    choices: Vec<Choice>,
    stored: Option<&Value>,
    ticked: Ticked,
    help: Option<impl IntoView + 'static>,
) -> AnyView {
    let listed: Vec<String> = stored
        .and_then(Value::as_array)
        .map(|items| items.iter().map(display_value).collect())
        .unwrap_or_default();
    let boxes = choices
        .into_iter()
        .map(|choice| {
            let on = listed.contains(&choice.value) == (ticked == Ticked::Listed);
            view! {
                <label class="settings-toggle">
                    <input type="checkbox" name=key value=choice.value checked=on/>
                    {choice.label}
                </label>
            }
        })
        .collect_view();
    view! {
        <fieldset class="access">
            <legend>{label}</legend>
            {boxes}
            {help}
        </fieldset>
    }
    .into_any()
}

/// A `Choice` field.
fn choice_field(
    key: &'static str,
    label: &'static str,
    choices: Vec<Choice>,
    stored: Option<&Value>,
    help: Option<impl IntoView + 'static>,
) -> AnyView {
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

/// A stored value as a form shows it.
fn display_value(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// A bit rate in Mbit/s, empty for none.
fn megabits_value(value: &Value) -> String {
    match value.as_f64() {
        Some(bits) if bits > 0.0 => {
            let megabits = bits / 1_000_000.0;
            format!("{megabits}")
        }
        _ => String::new(),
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

/// A stored list, one value per line.
fn lines_value(value: &Value) -> String {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .map(display_value)
                .collect::<Vec<String>>()
                .join("\n")
        })
        .unwrap_or_default()
}

/// A stored list of name and id pairs, one name per line.
fn named_lines_value(value: &Value) -> String {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.get("Name").and_then(Value::as_str))
                .collect::<Vec<&str>>()
                .join("\n")
        })
        .unwrap_or_default()
}

/// The day of a stored date and time (`YYYY-MM-DD`).
fn day_value(value: &Value) -> String {
    value
        .as_str()
        .and_then(|text| text.get(..10))
        .unwrap_or_default()
        .to_owned()
}

/// The non-empty lines of a posted text, trimmed.
fn posted_lines(text: &str) -> impl Iterator<Item = &str> {
    text.lines().map(str::trim).filter(|line| !line.is_empty())
}

/// Posted names as name and id pairs, keeping the stored pair of a
/// name.
fn posted_names(stored: Option<&Value>, text: &str) -> Value {
    let kept: Vec<&Value> = stored
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .collect();
    let mut named = Vec::new();
    for name in posted_lines(text) {
        let known = kept
            .iter()
            .find(|item| item.get("Name").and_then(Value::as_str) == Some(name));
        named.push(known.map_or_else(
            || serde_json::json!({ "Name": name }),
            |item| (*item).clone(),
        ));
    }
    Value::Array(named)
}

/// A posted whole number, none when empty, `None` when not a number.
fn posted_number(text: &str) -> Option<Value> {
    let text = text.trim();
    if text.is_empty() {
        return Some(Value::Null);
    }
    text.parse::<i64>().ok().map(Value::from)
}

/// A posted number with decimals, none when empty, `None` when not a
/// finite number.
fn posted_decimal(text: &str) -> Option<Value> {
    let text = text.trim();
    if text.is_empty() {
        return Some(Value::Null);
    }
    text.parse::<f64>()
        .ok()
        .filter(|number| number.is_finite())
        .map(Value::from)
}

/// A posted day as a stored date and time.
fn posted_day(stored: Option<&Value>, text: &str) -> Option<Value> {
    let day = text.trim();
    if day.is_empty() {
        return Some(Value::Null);
    }
    if NaiveDate::parse_from_str(day, "%Y-%m-%d").is_err() {
        return None;
    }
    if let Some(stored) = stored
        .and_then(Value::as_str)
        .filter(|stored| stored.starts_with(day))
    {
        return Some(Value::String(stored.to_owned()));
    }
    Some(Value::String(format!("{day}T00:00:00.0000000Z")))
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
            FieldKind::NumberList => posted.and_then(posted_numbers),
            FieldKind::Paragraph => posted.map(|text| Value::String(text.trim().to_owned())),
            FieldKind::Lines => posted.map(|text| {
                Value::Array(
                    posted_lines(text)
                        .map(|line| Value::String(line.to_owned()))
                        .collect(),
                )
            }),
            FieldKind::NamedLines => posted.map(|text| posted_names(stored, text)),
            FieldKind::OptionalNumber => posted.and_then(posted_number),
            FieldKind::OptionalDecimal => posted.and_then(posted_decimal),
            FieldKind::Date => posted.and_then(|text| posted_day(stored, text)),
            FieldKind::Secret => posted
                .filter(|text| !text.is_empty())
                .map(|text| Value::String(text.to_owned())),
            FieldKind::Decimal => posted
                .and_then(|text| text.trim().parse::<f64>().ok())
                .filter(|number| number.is_finite())
                .map(Value::from),
            FieldKind::Megabits => {
                let megabits = posted
                    .map(str::trim)
                    .filter(|text| !text.is_empty())
                    .map_or(Some(0.0), |text| text.parse::<f64>().ok());
                #[expect(clippy::cast_possible_truncation, reason = "a bit rate far below 2^63")]
                megabits
                    .filter(|megabits| megabits.is_finite() && *megabits >= 0.0)
                    .map(|megabits| Value::from((megabits * 1_000_000.0).floor() as i64))
            }
            FieldKind::Checkboxes(choices) => {
                let ticked: Vec<Value> = form
                    .values(field.key)
                    .filter(|text| choices.iter().any(|choice| choice.value == *text))
                    .map(|text| Value::String(text.to_owned()))
                    .collect();
                Some(Value::Array(ticked))
            }
            FieldKind::Unticked(choices) => {
                let ticked: Vec<&str> = form.values(field.key).collect();
                let mut unticked: Vec<Value> = stored
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter(|value| {
                        !choices
                            .iter()
                            .any(|choice| choice.value == display_value(value))
                    })
                    .cloned()
                    .collect();
                for choice in choices {
                    if !ticked.contains(&choice.value.as_str()) {
                        unticked.push(Value::String(choice.value.clone()));
                    }
                }
                Some(Value::Array(unticked))
            }
            FieldKind::Choice(choices) => posted
                .filter(|text| choices.iter().any(|choice| choice.value == *text))
                .map(|text| chosen_value(stored, text)),
        };
        if let Some(new) = new {
            object.insert(field.key.to_owned(), new);
        }
    }
}

/// The whole numbers above zero in `text`, separated by commas; `None`
/// when there are none.
fn posted_numbers(text: &str) -> Option<Value> {
    let numbers: Vec<Value> = text
        .split(',')
        .filter_map(|item| item.trim().parse::<u32>().ok())
        .filter(|number| *number > 0)
        .map(Value::from)
        .collect();
    (!numbers.is_empty()).then_some(Value::Array(numbers))
}

/// A choice in the stored value's type.
fn chosen_value(stored: Option<&Value>, text: &str) -> Value {
    match (stored, text) {
        (_, "") => Value::Null,
        (Some(Value::Bool(_)), "true") => Value::Bool(true),
        (Some(Value::Bool(_)), "false") => Value::Bool(false),
        (None | Some(Value::Null | Value::Number(_)), number) => number
            .parse::<i64>()
            .map_or_else(|_| Value::String(number.to_owned()), Value::from),
        _ => Value::String(text.to_owned()),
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
    fn unticked_choices_are_listed() {
        let lrclib = Choice {
            value: "LrcLib Lyrics".to_owned(),
            label: "LrcLib Lyrics".to_owned(),
        };
        let sections = vec![ConfigSection {
            title: "Library",
            fields: vec![ConfigField::new(
                "DisabledLyricFetchers",
                "LabelLyricDownloaders",
                FieldKind::Unticked(vec![lrclib]),
            )],
        }];
        let mut config = serde_json::json!({"DisabledLyricFetchers": ["Gone", "LrcLib Lyrics"]});
        apply(
            &sections,
            &mut config,
            &PostedForm::parse("DisabledLyricFetchers=LrcLib+Lyrics"),
        );
        assert_eq!(
            config,
            serde_json::json!({"DisabledLyricFetchers": ["Gone"]}),
            "ticked: no longer disabled; others kept"
        );
        apply(&sections, &mut config, &PostedForm::parse(""));
        assert_eq!(
            config,
            serde_json::json!({"DisabledLyricFetchers": ["Gone", "LrcLib Lyrics"]})
        );
    }

    #[test]
    fn rates_ticks_and_numbered_choices() {
        let numbered = vec![
            Choice {
                value: String::new(),
                label: "none".to_owned(),
            },
            Choice {
                value: "13".to_owned(),
                label: "PG-13".to_owned(),
            },
        ];
        let kinds = vec![
            ConfigField::new("Rate", "Rate", FieldKind::Megabits),
            ConfigField::new("Rating", "Rating", FieldKind::Choice(numbered)),
            ConfigField::new(
                "Unrated",
                "Unrated",
                FieldKind::Checkboxes(vec![Choice {
                    value: "Movie".to_owned(),
                    label: "Movie".to_owned(),
                }]),
            ),
        ];
        let sections = vec![ConfigSection {
            title: "Parental",
            fields: kinds,
        }];
        let mut config = serde_json::json!({"Rate": 0, "Rating": null, "Unrated": []});
        apply(
            &sections,
            &mut config,
            &PostedForm::parse("Rate=2.5&Rating=13&Unrated=Movie&Unrated=Nope"),
        );
        assert_eq!(
            config,
            serde_json::json!({"Rate": 2_500_000, "Rating": 13, "Unrated": ["Movie"]})
        );
        apply(&sections, &mut config, &PostedForm::parse("Rate=&Rating="));
        assert_eq!(
            config,
            serde_json::json!({"Rate": 0, "Rating": null, "Unrated": []})
        );
        assert_eq!(megabits_value(&serde_json::json!(2_500_000)), "2.5");
    }

    #[test]
    fn lists_show_comma_separated() {
        assert_eq!(list_value(&serde_json::json!(["a", "b"])), "a, b");
        assert_eq!(display_value(&serde_json::json!(8096)), "8096");
    }

    #[test]
    fn days_keep_their_stored_time_and_empty_ones_clear() {
        let stored = Value::from("2020-01-02T13:14:15.0000000Z");
        assert_eq!(
            posted_day(Some(&stored), "2020-01-02"),
            Some(stored.clone())
        );
        assert_eq!(
            posted_day(Some(&stored), "2021-03-04"),
            Some(Value::from("2021-03-04T00:00:00.0000000Z"))
        );
        assert_eq!(posted_day(Some(&stored), " "), Some(Value::Null));
        assert_eq!(posted_day(Some(&stored), "2021-13-40"), None, "kept");
    }

    #[test]
    fn names_keep_their_stored_ids() {
        let stored = serde_json::json!([{"Name": "Warner", "Id": "1"}]);
        assert_eq!(
            posted_names(Some(&stored), "Warner\r\n\r\n  Legendary \n"),
            serde_json::json!([{"Name": "Warner", "Id": "1"}, {"Name": "Legendary"}])
        );
    }

    #[test]
    fn optional_numbers_clear_when_empty() {
        assert_eq!(posted_number(""), Some(Value::Null));
        assert_eq!(posted_number(" 7 "), Some(Value::from(7)));
        assert_eq!(posted_number("seven"), None);
        assert_eq!(posted_decimal("8.5"), Some(Value::from(8.5)));
        assert_eq!(posted_decimal("NaN"), None);
    }
}
