//! The `Authorization: MediaBrowser k="v", ...` header, parsed as
//! Jellyfin's `AuthorizationContext.GetAuthorization`/`GetParts`.

use std::collections::HashMap;

use crate::url_decode;

/// The parameters of a `MediaBrowser` (or, with legacy authorization,
/// `Emby`) header; `None` for any other scheme or no space.
#[must_use]
pub fn authorization_parameters(header: &str, legacy: bool) -> Option<HashMap<String, String>> {
    let (scheme, parameters) = header.split_once(' ')?;
    let known = scheme.eq_ignore_ascii_case("MediaBrowser")
        || (legacy && scheme.eq_ignore_ascii_case("Emby"));
    known.then(|| parse_parts(parameters))
}

/// `GetParts`: `key=value` pairs split on commas outside double quotes.
/// Keys are trimmed and case-sensitive (the last duplicate wins); values
/// lose surrounding `"` characters (not spaces) and are URL-decoded.
#[must_use]
pub fn parse_parts(text: &str) -> HashMap<String, String> {
    let mut parts = HashMap::new();
    let mut quoted = false;
    let mut start = 0;
    let mut key = String::new();
    for (index, character) in text.char_indices() {
        match character {
            '"' => quoted = !quoted,
            ',' if !quoted => {
                if start < index {
                    parts.insert(std::mem::take(&mut key), value(&text[start..index]));
                }
                start = index + 1;
            }
            '=' if !quoted => {
                key = text[start..index].trim().to_owned();
                start = index + 1;
            }
            _ => {}
        }
    }
    if start < text.len() {
        parts.insert(key, value(&text[start..]));
    }
    parts
}

fn value(raw: &str) -> String {
    url_decode(raw.trim_matches('"'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(text: &str) -> Vec<(String, String)> {
        let mut parts: Vec<_> = parse_parts(text).into_iter().collect();
        parts.sort();
        parts
    }

    fn pairs(expected: &[(&str, &str)]) -> Vec<(String, String)> {
        expected
            .iter()
            .map(|&(key, value)| (key.to_owned(), value.to_owned()))
            .collect()
    }

    /// Jellyfin's `GetParts_ValidAuthHeader_Success_Data`.
    #[test]
    fn jellyfin_cases() {
        assert_eq!(
            parts("x=\"123,123\",y=\"123\""),
            pairs(&[("x", "123,123"), ("y", "123")])
        );
        assert_eq!(
            parts("x=\"123,123\",         y=\"123\",z=\"'hi'\""),
            pairs(&[("x", "123,123"), ("y", "123"), ("z", "'hi'")])
        );
        assert_eq!(parts("x=\"ab\""), pairs(&[("x", "ab")]));
        assert_eq!(parts("param=Hörbücher"), pairs(&[("param", "Hörbücher")]));
        assert_eq!(
            parts("param=%22%Hörbücher"),
            pairs(&[("param", "\"%Hörbücher")])
        );
    }

    #[test]
    fn quirks_are_kept() {
        // Spaces before a quoted value are not trimmed, so the quote stays.
        assert_eq!(parts("a= \"b\""), pairs(&[("a", " \"b")]));
        // Keys are case-sensitive; the last duplicate wins.
        assert_eq!(parts("a=1,A=2,a=3"), pairs(&[("A", "2"), ("a", "3")]));
        // An empty quoted value is kept; a bare empty one is not.
        assert_eq!(parts("a=\"\",b="), pairs(&[("a", "")]));
    }

    #[test]
    fn schemes() {
        let header = "MediaBrowser Client=\"Web\", Token=\"abc\"";
        let parameters = authorization_parameters(header, false).unwrap();
        assert_eq!(parameters["Token"], "abc");
        assert_eq!(parameters["Client"], "Web");
        assert!(authorization_parameters("emby Token=x", false).is_none());
        assert!(authorization_parameters("emby Token=x", true).is_some());
        assert!(authorization_parameters("Bearer abc", true).is_none());
        assert!(authorization_parameters("MediaBrowser", true).is_none());
    }
}
