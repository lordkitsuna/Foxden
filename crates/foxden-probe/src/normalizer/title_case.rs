//! `TextInfo.ToTitleCase` (invariant culture): each word's first letter
//! uppercased, the rest lowercased unless the word has no lowercase letter
//! (acronyms stay). Letters and numbers make up words, as in .NET; .NET
//! also counts combining marks, which this treats as separators.

/// `text` in title case.
#[must_use]
pub fn title_case(text: &str) -> String {
    let characters: Vec<char> = text.chars().collect();
    let mut result = String::with_capacity(text.len());
    let mut index = 0;
    while index < characters.len() {
        let first = characters[index];
        index += 1;
        if !first.is_alphabetic() {
            result.push(first);
            continue;
        }
        result.push(simple_upper(first));
        let mut segment_start = index;
        let mut has_lowercase = first.is_lowercase();
        while index < characters.len() {
            let character = characters[index];
            if character.is_alphabetic() {
                has_lowercase |= character.is_lowercase();
                index += 1;
            } else if character == '\'' {
                index += 1;
                push_rest(
                    &mut result,
                    &characters[segment_start..index],
                    has_lowercase,
                );
                segment_start = index;
                has_lowercase = true;
            } else if character.is_numeric() {
                index += 1;
            } else {
                break;
            }
        }
        push_rest(
            &mut result,
            &characters[segment_start..index],
            has_lowercase,
        );
    }
    result
}

/// The rest of a word: lowercased when the word has a lowercase letter,
/// as it is otherwise (an acronym).
fn push_rest(result: &mut String, rest: &[char], word_has_lowercase: bool) {
    if !word_has_lowercase {
        result.extend(rest);
        return;
    }
    for character in rest {
        result.extend(character.to_lowercase());
    }
}

fn simple_upper(character: char) -> char {
    let mut upper = character.to_uppercase();
    match (upper.next(), upper.next()) {
        (Some(single), None) => single,
        _ => character,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words() {
        assert_eq!(title_case("lead vocals"), "Lead Vocals");
        assert_eq!(title_case("eLECTRIC guitar"), "Electric Guitar");
        assert_eq!(title_case("DJ"), "DJ", "acronyms stay");
        assert_eq!(title_case("rock'n'roll"), "Rock'n'roll");
        assert_eq!(title_case("3rd violin"), "3Rd Violin");
        assert_eq!(title_case("double-bass"), "Double-Bass");
    }
}
