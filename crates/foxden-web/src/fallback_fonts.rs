//! `FallbackFonts`: the server's fallback fonts for ASS subtitles, asked
//! for as jellyfin-web's `renderSsaAss` asks: when the `encoding` named
//! configuration's `EnableFallbackFont` is on, every file `GET
//! FallbackFont/Fonts` lists, fetched from `FallbackFont/Fonts/{name}`
//! with the API key. The renderer puts them behind each style's own font
//! (`ass_canvas`), where libass would fall back to them. Compiled on the
//! server too (islands are), where it is never called.

use serde::Deserialize;

use crate::browser_api::BrowserApi;

/// Who asks for the fallback fonts.
#[derive(Debug, Clone)]
pub struct FallbackFonts {
    api: BrowserApi,
    /// For the font addresses: the browser fetches them without our
    /// headers.
    api_key: String,
}

/// The `encoding` named configuration's field read (users who are not
/// administrators get it too).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct FallbackSwitch {
    #[serde(default)]
    enable_fallback_font: bool,
}

/// A `FontFile` of the list, the field read.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct FontFile {
    name: Option<String>,
}

impl FallbackFonts {
    pub fn new(api: BrowserApi, api_key: String) -> Self {
        Self { api, api_key }
    }

    /// The fonts' addresses (relative to `<base href>`) in the list's
    /// order; none when the switch is off or a request fails (the
    /// subtitles then show with the video's fonts alone).
    pub async fn urls(&self) -> Vec<String> {
        let switch: Result<FallbackSwitch, _> =
            self.api.get_json("System/Configuration/encoding").await;
        if !switch.is_ok_and(|switch| switch.enable_fallback_font) {
            return Vec::new();
        }
        let Ok(files) = self
            .api
            .get_json::<Vec<FontFile>>("FallbackFont/Fonts")
            .await
        else {
            return Vec::new();
        };
        let mut urls = Vec::new();
        for file in files {
            if let Some(name) = file.name {
                urls.push(font_url(&name, &self.api_key));
            }
        }
        urls
    }
}

/// The address of the fallback font file `name`.
fn font_url(name: &str, api_key: &str) -> String {
    format!(
        "FallbackFont/Fonts/{}?ApiKey={api_key}",
        uri_component(name)
    )
}

/// `text` escaped as JavaScript's `encodeURIComponent` escapes it (which
/// jellyfin-web uses for the name): UTF-8 bytes as `%XX`, except letters,
/// digits and `-_.!~*'()`.
fn uri_component(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            escaped.push(char::from(byte));
        } else {
            escaped.push_str(&format!("%{byte:02X}"));
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn font_names_are_escaped_like_encode_uri_component() {
        assert_eq!(
            font_url("Noto Sans CJK (JP).otf", "key"),
            "FallbackFont/Fonts/Noto%20Sans%20CJK%20(JP).otf?ApiKey=key"
        );
        assert_eq!(uri_component("a&b/c?é#"), "a%26b%2Fc%3F%C3%A9%23");
        assert_eq!(uri_component("A-z_0.9!~*'"), "A-z_0.9!~*'");
    }

    #[test]
    fn the_switch_is_off_unless_the_configuration_says_on() {
        let read = |json: &str| {
            leptos::serde_json::from_str::<FallbackSwitch>(json)
                .expect("an encoding configuration")
                .enable_fallback_font
        };
        assert!(!read("{}"), "missing: Jellyfin's default, off");
        assert!(!read(
            r#"{"EnableFallbackFont":false,"FallbackFontPath":null}"#
        ));
        assert!(read(
            r#"{"EnableFallbackFont":true,"EncoderPreset":"fast"}"#
        ));
        let files: Vec<FontFile> =
            leptos::serde_json::from_str(r#"[{"Name":"a.ttf","Size":3},{"Name":null}]"#)
                .expect("a font list");
        let names: Vec<Option<String>> = files.into_iter().map(|file| file.name).collect();
        assert_eq!(names, [Some("a.ttf".to_owned()), None]);
    }
}
