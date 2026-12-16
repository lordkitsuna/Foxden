//! `wildcard`: one path segment against a pattern with `*` (any run) and
//! `?` (one character), ignoring case as `char.ToLowerInvariant` does.

/// Whether `text` (one segment, no `/`) matches `pattern`.
#[must_use]
pub fn matches(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().flat_map(char::to_lowercase).collect();
    let text: Vec<char> = text.chars().flat_map(char::to_lowercase).collect();
    matches_chars(&pattern, &text)
}

/// Iterative wildcard matching with one backtrack point for the last `*`.
fn matches_chars(pattern: &[char], text: &[char]) -> bool {
    let mut pattern_index = 0;
    let mut text_index = 0;
    let mut star: Option<usize> = None;
    let mut star_text = 0;
    while text_index < text.len() {
        match pattern.get(pattern_index) {
            Some('*') => {
                star = Some(pattern_index);
                star_text = text_index;
                pattern_index += 1;
            }
            Some(&expected) if expected == '?' || expected == text[text_index] => {
                pattern_index += 1;
                text_index += 1;
            }
            _ => {
                let Some(star_index) = star else {
                    return false;
                };
                pattern_index = star_index + 1;
                star_text += 1;
                text_index = star_text;
            }
        }
    }
    pattern[pattern_index..]
        .iter()
        .all(|&character| character == '*')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stars_questions_and_case() {
        assert!(matches("sample.???", "Sample.MKV"), "three characters");
        assert!(!matches("sample.???", "sample.webm"), "exactly three");
        assert!(matches("*.sample.*", "movie.sample.mp4"), "two stars");
        assert!(matches(".*", ".hidden"), "dot files");
        assert!(!matches(".*", "file"), "needs the dot");
        assert!(matches("*", ""), "star matches nothing");
        assert!(!matches("?", ""), "question needs one");
    }
}
