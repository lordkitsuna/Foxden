//! .NET's `StringComparer.OrdinalIgnoreCase`: characters compared after
//! simple (one-to-one) uppercasing, so `ß` stays `ß`.

/// `text` folded so that equal folds mean equal under `OrdinalIgnoreCase`.
#[must_use]
pub fn fold(text: &str) -> String {
    text.chars().map(upper).collect()
}

/// Whether `left` and `right` are equal ignoring case.
#[must_use]
pub fn eq(left: &str, right: &str) -> bool {
    left.chars().map(upper).eq(right.chars().map(upper))
}

/// `text.Replace(from, to, StringComparison.OrdinalIgnoreCase)`; `from`
/// must not be empty.
#[must_use]
pub fn replace(text: &str, from: &str, to: &str) -> String {
    let needle: Vec<char> = from.chars().map(upper).collect();
    let haystack: Vec<(usize, char)> = text.char_indices().collect();
    if needle.is_empty() || haystack.len() < needle.len() {
        return text.to_owned();
    }
    let mut result = String::with_capacity(text.len());
    let mut copied_to = 0;
    let mut position = 0;
    while position + needle.len() <= haystack.len() {
        let window = &haystack[position..position + needle.len()];
        if window
            .iter()
            .map(|(_, c)| upper(*c))
            .eq(needle.iter().copied())
        {
            let start = haystack[position].0;
            result.push_str(&text[copied_to..start]);
            result.push_str(to);
            position += needle.len();
            copied_to = haystack
                .get(position)
                .map_or(text.len(), |(offset, _)| *offset);
        } else {
            position += 1;
        }
    }
    result.push_str(&text[copied_to..]);
    result
}

/// The simple uppercase mapping, or the character itself when uppercasing
/// would give several characters.
fn upper(character: char) -> char {
    let mut mapped = character.to_uppercase();
    match (mapped.next(), mapped.next()) {
        (Some(single), None) => single,
        _ => character,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_and_replaces_ignoring_case() {
        assert!(eq("Ärger", "äRGER"), "simple uppercase");
        assert!(!eq("straße", "STRASSE"), "no full case folding");
        assert_eq!(replace("ac/dc and Ac/Dc", "AC/DC", "|"), "| and |");
        assert_eq!(replace("X feat. Y", " FEAT. ", " | "), "X | Y");
        assert_eq!(replace("abc", "abcd", "|"), "abc");
        assert_eq!(fold("Größe"), "GRößE".replace('ö', "Ö"));
    }
}
