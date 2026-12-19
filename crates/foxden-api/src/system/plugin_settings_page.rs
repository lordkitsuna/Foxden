//! The settings page generated for a plugin (ADR 0061), in jellyfin-web's
//! plugin page form: a `data-role="page"` view with `emby-*` fields, one
//! per setting of the schema, and a controller module shared by all
//! (`plugin-settings.js`) that reads and saves the configuration through
//! `ApiClient`. Values are never in the page (it is served anonymously,
//! as Jellyfin serves plugin pages); the controller fetches them.

use foxden_core::Setting;
use foxden_core::SettingKind;
use foxden_core::SettingsSchema;
use foxden_db::Plugin;
use foxden_model::JfGuid;

/// The controller every generated page names.
pub const CONTROLLER: &str = include_str!("../../assets/plugin-settings.js");

/// The name of plugin `id`'s page (`/web/ConfigurationPage?name=`).
pub fn page_name(plugin: &Plugin) -> String {
    format!("plugin-{}", JfGuid::from(plugin.id))
}

/// The name its controller is served under.
pub fn controller_name(plugin: &Plugin) -> String {
    format!("{}.js", page_name(plugin))
}

/// `plugin`'s page, its fields from `schema`.
pub fn html(plugin: &Plugin, schema: &SettingsSchema) -> String {
    let mut fields = String::new();
    for setting in schema.settings() {
        field(&mut fields, setting);
    }
    format!(
        concat!(
            "<div data-role=\"page\" class=\"page type-interior pluginConfigurationPage\" ",
            "data-require=\"emby-input,emby-button,emby-select,emby-checkbox,emby-textarea\" ",
            "data-controller=\"__plugin/{controller}\" data-plugin-id=\"{id}\" ",
            "data-refused=\"{refused}\">\n",
            "<div data-role=\"content\"><div class=\"content-primary\">\n",
            "<div class=\"verticalSection\"><h2 class=\"sectionTitle\">{name}</h2>",
            "<div class=\"fieldDescription\">{description}</div></div>\n",
            "<form class=\"pluginConfigurationForm\">\n{fields}",
            "<button is=\"emby-button\" type=\"submit\" class=\"raised button-submit block\">",
            "<span>${{Save}}</span></button>\n",
            "</form></div></div></div>\n",
        ),
        controller = escaped(&controller_name(plugin)),
        id = JfGuid::from(plugin.id),
        refused = "${ErrorDefault}",
        name = escaped(&plugin.name),
        description = escaped(&plugin.description),
        fields = fields,
    )
}

/// One setting's field, appended to `out`.
fn field(out: &mut String, setting: &Setting) {
    let id = format!("setting-{}", setting.name);
    let label = escaped(setting.label.as_deref().unwrap_or(&setting.name));
    let data = format!(
        "id=\"{id}\" data-setting=\"{name}\" data-kind=\"{kind}\"",
        id = escaped(&id),
        name = escaped(&setting.name),
        kind = setting.kind.as_str(),
    );
    let description_class = if setting.kind == SettingKind::Boolean {
        "fieldDescription checkboxFieldDescription"
    } else {
        "fieldDescription"
    };
    let description = match &setting.description {
        Some(text) => format!("<div class=\"{description_class}\">{}</div>", escaped(text)),
        None => String::new(),
    };
    let html = match setting.kind {
        SettingKind::Boolean => format!(
            "<div class=\"checkboxContainer checkboxContainer-withDescription\"><label>\
             <input is=\"emby-checkbox\" type=\"checkbox\" {data}/><span>{label}</span></label>\
             {description}</div>"
        ),
        SettingKind::String if !setting.choices.is_empty() => {
            use std::fmt::Write;

            let mut options = String::new();
            for choice in &setting.choices {
                let choice = escaped(choice);
                let _ = write!(options, "<option value=\"{choice}\">{choice}</option>");
            }
            format!(
                "<div class=\"selectContainer\"><select is=\"emby-select\" {data} \
                 label=\"{label}\">{options}</select>{description}</div>"
            )
        }
        SettingKind::String if setting.multiline => textarea(&data, &label, &description),
        SettingKind::StringList => textarea(&data, &label, &description),
        SettingKind::String | SettingKind::Integer | SettingKind::Number => {
            let attributes = input_attributes(setting);
            format!(
                "<div class=\"inputContainer\"><input is=\"emby-input\" {data} \
                 label=\"{label}\"{attributes}/>{description}</div>"
            )
        }
    };
    out.push_str(&html);
    out.push('\n');
}

/// A field over several lines (a multiline `String`, a `StringList`).
fn textarea(data: &str, label: &str, description: &str) -> String {
    format!(
        "<div class=\"inputContainer\"><textarea is=\"emby-textarea\" {data} \
         label=\"{label}\" rows=\"4\"></textarea>{description}</div>"
    )
}

/// An input's type and limits.
fn input_attributes(setting: &Setting) -> String {
    use std::fmt::Write;

    let mut attributes = String::new();
    match setting.kind {
        SettingKind::Integer | SettingKind::Number => {
            attributes.push_str(" type=\"number\"");
            let step = if setting.kind == SettingKind::Integer {
                "1"
            } else {
                "any"
            };
            let _ = write!(attributes, " step=\"{step}\"");
            if let Some(minimum) = setting.minimum {
                let _ = write!(attributes, " min=\"{minimum}\"");
            }
            if let Some(maximum) = setting.maximum {
                let _ = write!(attributes, " max=\"{maximum}\"");
            }
        }
        _ => {
            // `new-password`: browsers fill no saved sign-in into a secret.
            let (kind, complete) = if setting.secret {
                ("password", "new-password")
            } else {
                ("text", "off")
            };
            let _ = write!(attributes, " type=\"{kind}\" autocomplete=\"{complete}\"");
            if let Some(longest) = setting.max_length {
                let _ = write!(attributes, " maxlength=\"{longest}\"");
            }
        }
    }
    attributes
}

/// `text` safe in HTML text and quoted attributes; `${` is broken up so
/// jellyfin-web's `translateHtml` leaves it alone.
fn escaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            '$' => out.push_str("&#36;"),
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_text_is_escaped() {
        assert_eq!(
            escaped(r#"<b a="1">'&${Save}"#),
            "&lt;b a=&quot;1&quot;&gt;&#39;&amp;&#36;{Save}"
        );
    }
}
