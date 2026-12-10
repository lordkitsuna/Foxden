//! `SettingsSchema`: the settings a plugin declares (ADR 0061), from
//! which the dashboard draws its settings page and against which its
//! configuration is checked. Written by the plugin as JSON:
//! `[{"Name": "Url", "Type": "String", "Label": "Server address",
//! "Description": "...", "Default": "...", ...}, ...]`, an array so the
//! order holds. Types: `String` (with `Choices`, `MaxLength`, `Secret`
//! or `Multiline`), `Integer` and `Number` (with `Minimum` and
//! `Maximum`), `Boolean`, `StringList`.

use serde::Deserialize;
use serde::Serialize;
use serde_json::Map;
use serde_json::Value;

/// The most settings a schema holds.
pub const MAX_SETTINGS: usize = 100;
/// The longest string value unless a setting says otherwise.
pub const MAX_STRING: usize = 65_536;
/// The most entries of a `StringList`.
pub const MAX_LIST: usize = 1_000;
const MAX_NAME: usize = 100;
const MAX_LABEL: usize = 200;
const MAX_DESCRIPTION: usize = 2_000;
const MAX_CHOICES: usize = 200;
const MAX_CHOICE: usize = 1_000;
/// The largest whole number a JSON reader everywhere keeps exactly (2^53).
const MAX_WHOLE: f64 = 9_007_199_254_740_992.0;

/// A setting's type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SettingKind {
    String,
    Integer,
    Number,
    Boolean,
    StringList,
}

impl SettingKind {
    /// Its name, as the schema writes it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::String => "String",
            Self::Integer => "Integer",
            Self::Number => "Number",
            Self::Boolean => "Boolean",
            Self::StringList => "StringList",
        }
    }
}

/// One setting.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
pub struct Setting {
    /// The configuration's key: letters, digits and `_`.
    pub name: String,
    /// Its type (`Type`).
    #[serde(rename = "Type")]
    pub kind: SettingKind,
    /// What the page calls it (the name when absent).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// A hint shown under it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// The value until one is set (the type's empty value when absent).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    /// The only values a `String` may take.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<String>,
    /// A number's least value (whole, within ±2^53, for an `Integer`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minimum: Option<f64>,
    /// A number's greatest value (as `minimum`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maximum: Option<f64>,
    /// A `String`'s or a list entry's most characters (up to `MAX_STRING`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_length: Option<usize>,
    /// A `String` shown masked (a password or token).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub secret: bool,
    /// A `String` edited over several lines.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub multiline: bool,
}

impl Setting {
    /// The value until one is set.
    #[must_use]
    pub fn default_value(&self) -> Value {
        if let Some(default) = &self.default {
            return default.clone();
        }
        match self.kind {
            SettingKind::String => Value::String(self.choices.first().cloned().unwrap_or_default()),
            #[expect(
                clippy::cast_possible_truncation,
                reason = "an Integer's bounds are whole and within 2^53"
            )]
            SettingKind::Integer => Value::from(self.empty_number() as i64),
            SettingKind::Number => Value::from(self.empty_number()),
            SettingKind::Boolean => Value::Bool(false),
            SettingKind::StringList => Value::Array(Vec::new()),
        }
    }

    /// Zero, or the bound nearest it.
    fn empty_number(&self) -> f64 {
        let low = self.minimum.unwrap_or(f64::MIN);
        let high = self.maximum.unwrap_or(f64::MAX);
        0.0_f64.max(low).min(high)
    }

    /// Why `value` cannot be this setting's, if it cannot.
    #[must_use]
    pub fn problem(&self, value: &Value) -> Option<String> {
        let name = &self.name;
        match self.kind {
            SettingKind::String => {
                let Some(text) = value.as_str() else {
                    return Some(format!("{name} must be a string."));
                };
                if text.chars().count() > self.max_length.unwrap_or(MAX_STRING) {
                    return Some(format!("{name} is too long."));
                }
                if !self.choices.is_empty() && !self.choices.iter().any(|choice| choice == text) {
                    return Some(format!("{name} must be one of its choices."));
                }
                None
            }
            SettingKind::Integer => {
                let Some(number) = value.as_i64() else {
                    return Some(format!("{name} must be a whole number (2.0 is not one)."));
                };
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "an Integer's bounds are whole and within 2^53"
                )]
                let low = self.minimum.is_some_and(|minimum| number < minimum as i64);
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "an Integer's bounds are whole and within 2^53"
                )]
                let high = self.maximum.is_some_and(|maximum| number > maximum as i64);
                (low || high).then(|| format!("{name} is out of range."))
            }
            SettingKind::Number => {
                let Some(number) = value.as_f64() else {
                    return Some(format!("{name} must be a number."));
                };
                let low = self.minimum.is_some_and(|minimum| number < minimum);
                let high = self.maximum.is_some_and(|maximum| number > maximum);
                (low || high).then(|| format!("{name} is out of range."))
            }
            SettingKind::Boolean => {
                (!value.is_boolean()).then(|| format!("{name} must be true or false."))
            }
            SettingKind::StringList => {
                let Some(entries) = value.as_array() else {
                    return Some(format!("{name} must be a list of strings."));
                };
                let longest = self.max_length.unwrap_or(MAX_STRING);
                let fits = entries.len() <= MAX_LIST
                    && entries.iter().all(|entry| {
                        entry
                            .as_str()
                            .is_some_and(|text| text.chars().count() <= longest)
                    });
                (!fits).then(|| format!("{name} must be a list of up to {MAX_LIST} short strings."))
            }
        }
    }

    /// Why this setting is not well formed, if it is not.
    fn definition_problem(&self) -> Option<String> {
        let name = &self.name;
        let good_name = !name.is_empty()
            && name.len() <= MAX_NAME
            && name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_');
        if !good_name {
            return Some(format!(
                "{name:?} is not a setting name (letters, digits and _)."
            ));
        }
        if let Some(problem) = self.text_problem() {
            return Some(problem);
        }
        if let Some(problem) = self.kind_problem() {
            return Some(problem);
        }
        // An explicit default, or the type's empty value (a first choice
        // longer than MaxLength, say).
        self.problem(&self.default_value())
            .map(|problem| format!("Default: {problem}"))
    }

    /// Why its label, description or choices are too long, if they are.
    fn text_problem(&self) -> Option<String> {
        let name = &self.name;
        if let Some(label) = &self.label
            && label.chars().count() > MAX_LABEL
        {
            return Some(format!(
                "{name}: the Label holds up to {MAX_LABEL} characters."
            ));
        }
        if let Some(description) = &self.description
            && description.chars().count() > MAX_DESCRIPTION
        {
            return Some(format!(
                "{name}: the Description holds up to {MAX_DESCRIPTION} characters."
            ));
        }
        if self.choices.len() > MAX_CHOICES {
            return Some(format!("{name}: up to {MAX_CHOICES} Choices."));
        }
        if self
            .choices
            .iter()
            .any(|choice| choice.chars().count() > MAX_CHOICE)
        {
            return Some(format!(
                "{name}: a choice holds up to {MAX_CHOICE} characters."
            ));
        }
        None
    }

    /// Why its options do not suit its type, if they do not.
    fn kind_problem(&self) -> Option<String> {
        let name = &self.name;
        let string_only = !self.choices.is_empty() || self.secret || self.multiline;
        if string_only && self.kind != SettingKind::String {
            return Some(format!(
                "{name}: Choices, Secret and Multiline are for String settings."
            ));
        }
        if self.secret && (self.multiline || !self.choices.is_empty()) {
            return Some(format!(
                "{name}: a Secret is one line of free text (no Multiline or Choices)."
            ));
        }
        if let Some(longest) = self.max_length {
            if !matches!(self.kind, SettingKind::String | SettingKind::StringList) {
                return Some(format!("{name}: MaxLength is for strings."));
            }
            if longest > MAX_STRING {
                return Some(format!("{name}: MaxLength is at most {MAX_STRING}."));
            }
        }
        let numeric = matches!(self.kind, SettingKind::Integer | SettingKind::Number);
        for bound in [self.minimum, self.maximum].into_iter().flatten() {
            if !numeric {
                return Some(format!("{name}: Minimum and Maximum are for numbers."));
            }
            let whole = bound.fract() == 0.0 && bound.abs() <= MAX_WHOLE;
            if self.kind == SettingKind::Integer && !whole {
                return Some(format!(
                    "{name}: an Integer's Minimum and Maximum are whole numbers within 2^53."
                ));
            }
        }
        if let (Some(minimum), Some(maximum)) = (self.minimum, self.maximum)
            && minimum > maximum
        {
            return Some(format!("{name}: Minimum is above Maximum."));
        }
        None
    }
}

/// A plugin's settings, in the order its page shows them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SettingsSchema {
    settings: Vec<Setting>,
}

impl SettingsSchema {
    /// The schema in `json`, or what is wrong with it.
    ///
    /// # Errors
    /// `json` is not a well-formed schema: every problem found.
    pub fn parse(json: &Value) -> Result<Self, Vec<String>> {
        let settings: Vec<Setting> = serde_json::from_value(json.clone())
            .map_err(|error| vec![format!("The settings schema: {error}")])?;
        let mut problems = Vec::new();
        if settings.len() > MAX_SETTINGS {
            problems.push(format!("A plugin has up to {MAX_SETTINGS} settings."));
        }
        for (index, setting) in settings.iter().enumerate() {
            if let Some(problem) = setting.definition_problem() {
                problems.push(problem);
            }
            if settings[..index]
                .iter()
                .any(|earlier| earlier.name == setting.name)
            {
                problems.push(format!("{} is named twice.", setting.name));
            }
        }
        if problems.is_empty() {
            Ok(Self { settings })
        } else {
            Err(problems)
        }
    }

    /// The settings, in order.
    #[must_use]
    pub fn settings(&self) -> &[Setting] {
        &self.settings
    }

    /// The configuration from `stored`: each setting's stored value when
    /// it still fits (a schema may have changed since), its default
    /// otherwise; nothing else.
    #[must_use]
    pub fn values(&self, stored: &Value) -> Map<String, Value> {
        let mut values = Map::new();
        for setting in &self.settings {
            let value = stored
                .get(&setting.name)
                .filter(|value| setting.problem(value).is_none())
                .cloned()
                .unwrap_or_else(|| setting.default_value());
            values.insert(setting.name.clone(), value);
        }
        values
    }

    /// The configuration `posted` asks for (absent settings at their
    /// default, unknown keys ignored, as Jellyfin reads a plugin's
    /// configuration), or every problem with it.
    ///
    /// # Errors
    /// `posted` is not an object, or a value does not fit its setting.
    pub fn checked(&self, posted: &Value) -> Result<Map<String, Value>, Vec<String>> {
        let Some(object) = posted.as_object() else {
            return Err(vec!["The configuration must be a JSON object.".to_owned()]);
        };
        let mut values = Map::new();
        let mut problems = Vec::new();
        for setting in &self.settings {
            match object.get(&setting.name) {
                Some(value) => match setting.problem(value) {
                    Some(problem) => problems.push(problem),
                    None => {
                        values.insert(setting.name.clone(), value.clone());
                    }
                },
                None => {
                    values.insert(setting.name.clone(), setting.default_value());
                }
            }
        }
        if problems.is_empty() {
            Ok(values)
        } else {
            Err(problems)
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn schema() -> SettingsSchema {
        SettingsSchema::parse(&json!([
            {"Name": "Url", "Type": "String", "Label": "Address", "MaxLength": 20},
            {"Name": "Mode", "Type": "String", "Choices": ["fast", "slow"]},
            {"Name": "Port", "Type": "Integer", "Minimum": 1, "Maximum": 65535, "Default": 8080},
            {"Name": "Ratio", "Type": "Number"},
            {"Name": "On", "Type": "Boolean", "Default": true},
            {"Name": "Users", "Type": "StringList"},
            {"Name": "Token", "Type": "String", "Secret": true},
        ]))
        .expect("a good schema")
    }

    #[test]
    fn values_fill_defaults_and_drop_what_no_longer_fits() {
        let stored = json!({"Url": "http://a", "Port": 99999, "Gone": 1, "Mode": "slow"});
        let values = Value::Object(schema().values(&stored));
        assert_eq!(
            values,
            json!({"Url": "http://a", "Mode": "slow", "Port": 8080, "Ratio": 0.0, "On": true, "Users": [], "Token": ""}),
            "stored, defaults and empty values"
        );
    }

    #[test]
    fn posted_values_are_checked() {
        let schema = schema();
        let posted = json!({"Url": "x", "Port": 2, "Ratio": 1.5, "Users": ["a"], "Extra": true});
        let values = schema.checked(&posted).expect("fits");
        assert_eq!(values["Mode"], "fast", "absent: the first choice");
        assert!(!values.contains_key("Extra"), "unknown keys ignored");
        let bad = json!({"Url": "a very long address indeed", "Mode": "medium", "Port": 1.5, "On": "yes", "Users": [1]});
        let problems = schema.checked(&bad).expect_err("refused");
        assert_eq!(problems.len(), 5, "{problems:?}");
        assert!(schema.checked(&json!([])).is_err(), "not an object");
    }

    #[test]
    fn malformed_schemas_are_refused() {
        let cases = [
            json!({"Name": "x"}),
            json!([{"Name": "a b", "Type": "String"}]),
            json!([{"Name": "a", "Type": "Colour"}]),
            json!([{"Name": "a", "Type": "Integer", "Secret": true}]),
            json!([{"Name": "a", "Type": "Integer", "Minimum": 5, "Maximum": 1}]),
            json!([{"Name": "a", "Type": "Boolean", "Default": "no"}]),
            json!([{"Name": "a", "Type": "String"}, {"Name": "a", "Type": "String"}]),
            json!([{"Name": "a", "Type": "String", "Unknown": 1}]),
            json!([{"Name": "a", "Type": "Integer", "Minimum": 0.5, "Maximum": 0.7}]),
            json!([{"Name": "a", "Type": "Integer", "Maximum": 1e300}]),
            json!([{"Name": "a", "Type": "String", "MaxLength": 100_000_000}]),
            json!([{"Name": "a", "Type": "Boolean", "MaxLength": 3}]),
            json!([{"Name": "a", "Type": "String", "MaxLength": 2, "Choices": ["long", "x"]}]),
            json!([{"Name": "a", "Type": "Integer", "Default": 2.0}]),
            json!([{"Name": "a", "Type": "String", "Secret": true, "Multiline": true}]),
            json!([{"Name": "a", "Type": "String", "Secret": true, "Choices": ["x"]}]),
        ];
        for case in cases {
            assert!(SettingsSchema::parse(&case).is_err(), "{case}");
        }
    }
}
