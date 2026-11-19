//! JSON-name → Rust-identifier mapping for generated object fields.

use std::mem;

/// Rust keywords (strict and weak/reserved) that may be prefixed with `r#`.
const KEYWORDS: &[&str] = &[
    "abstract", "as", "async", "await", "become", "box", "break", "const", "continue", "crate",
    "dyn", "else", "enum", "extern", "false", "final", "fn", "for", "gen", "if", "impl", "in",
    "let", "loop", "macro", "match", "mod", "move", "mut", "override", "priv", "pub", "ref",
    "return", "self", "static", "struct", "super", "trait", "true", "try", "type", "typeof",
    "union", "unsafe", "unsized", "use", "virtual", "where", "while", "yield",
];

/// Convert a JSON property name to a Rust field name (snake_case, with
/// acronyms split at camel-case boundaries, `r#` where needed).
pub fn snake_case(name: &str) -> String {
    let words = split_words(name);
    let joined = words.join("_");
    if KEYWORDS.contains(&joined.as_str()) {
        format!("r#{joined}")
    } else {
        joined
    }
}

/// Split an identifier into words at case and letter/digit boundaries.
///
/// `IsHD` → ["Is", "HD"], `ItemId` → ["Item", "Id"],
/// `ThreeLetterISOLanguageName` → ["Three", "Letter", "ISO", "Language",
/// "Name"], `Video3DFormat` → ["Video", "3", "D", "Format"],
/// `repositoryName` → ["repository", "Name"].
fn split_words(name: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut chars = name.chars().peekable();
    let mut prev = '\0';
    while let Some(c) = chars.next() {
        if !c.is_alphanumeric() {
            push(&mut words, &mut current);
            prev = c;
            continue;
        }
        let boundary = (c.is_uppercase() && (prev.is_lowercase() || prev.is_numeric()))
            || (c.is_uppercase()
                && prev.is_uppercase()
                && chars.peek().is_some_and(|n| n.is_lowercase()))
            || (prev.is_numeric() && c.is_alphabetic())
            || (prev.is_alphanumeric()
                && !prev.is_numeric()
                && c.is_numeric()
                && chars.peek().is_some_and(|n| n.is_uppercase()));
        if boundary && !current.is_empty() {
            push(&mut words, &mut current);
        }
        current.push(c);
        prev = c;
    }
    push(&mut words, &mut current);
    words
}

fn push(words: &mut Vec<String>, current: &mut String) {
    if !current.is_empty() {
        words.push(mem::take(current).to_ascii_lowercase());
    }
}

#[cfg(test)]
mod tests {
    use super::snake_case;

    #[test]
    fn snake_case_splits_acronyms_and_camel_case() {
        assert_eq!(snake_case("IsHD"), "is_hd");
        assert_eq!(snake_case("ItemId"), "item_id");
        assert_eq!(snake_case("IsAVC"), "is_avc");
        assert_eq!(snake_case("ParentIndexNumber"), "parent_index_number");
        assert_eq!(snake_case("AllowHWTranscoding"), "allow_hw_transcoding");
        assert_eq!(snake_case("EnableIPv4"), "enable_i_pv4");
        assert_eq!(snake_case("ETag"), "e_tag");
        assert_eq!(snake_case("UICulture"), "ui_culture");
        assert_eq!(
            snake_case("ThreeLetterISOLanguageName"),
            "three_letter_iso_language_name"
        );
        assert_eq!(snake_case("Video3DFormat"), "video_3_d_format");
        assert_eq!(snake_case("RemoteIPFilter"), "remote_ip_filter");
    }

    #[test]
    fn snake_case_passes_plain_names_through() {
        assert_eq!(snake_case("Name"), "name");
        assert_eq!(snake_case("changelog"), "changelog");
        assert_eq!(snake_case("repositoryName"), "repository_name");
        assert_eq!(snake_case("imageUrl"), "image_url");
    }

    #[test]
    fn snake_case_prefixes_keywords() {
        assert_eq!(snake_case("Type"), "r#type");
        assert_eq!(snake_case("Name"), "name");
    }
}
