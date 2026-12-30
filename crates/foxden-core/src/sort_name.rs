//! `sort_name`: an item's sort name, as Jellyfin's `BaseItem.SortName`
//! computes it (`CreateSortName`, `ModifySortChunks` and the Season,
//! Episode, Audio and Person overrides).
//!
//! Jellyfin transliterates sort names that are still not ASCII after
//! removing diacritics when ICU is available; we keep them as they are,
//! as Jellyfin does without ICU.

use std::sync::LazyLock;

use regex::Regex;

use crate::ItemKind;
use crate::dotnet_text;

static DECIMAL_DIGIT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\p{Nd}$").expect("built-in pattern compiles"));

/// The server's sort settings (`SortRemoveWords`, `SortRemoveCharacters`,
/// `SortReplaceCharacters`).
#[derive(Debug, Clone, Copy)]
pub struct SortOptions<'a> {
    pub remove_words: &'a [String],
    pub remove_characters: &'a [String],
    pub replace_characters: &'a [String],
}

/// What an item's sort name is made from.
#[derive(Debug, Clone, Copy)]
pub struct SortInput<'a> {
    pub kind: ItemKind,
    pub name: &'a str,
    /// A sort name set by the user or an NFO.
    pub forced: Option<&'a str>,
    pub parent_index_number: Option<i32>,
    pub index_number: Option<i32>,
}

/// The sort name of an item.
#[must_use]
pub fn sort_name(input: &SortInput<'_>, options: &SortOptions<'_>) -> String {
    if let Some(forced) = input.forced.filter(|forced| !forced.is_empty()) {
        return modify_sort_chunks(forced).to_lowercase();
    }
    let prefix = |number: Option<i32>, width: usize| {
        number.map_or_else(String::new, |number| {
            format!("{} - ", dotnet_text::zero_padded(number, width))
        })
    };
    match input.kind {
        ItemKind::Season => input.index_number.map_or_else(
            || input.name.to_owned(),
            |index| dotnet_text::zero_padded(index, 4),
        ),
        ItemKind::Episode => format!(
            "{}{}{}",
            prefix(input.parent_index_number, 3),
            prefix(input.index_number, 4),
            input.name
        ),
        ItemKind::Audio => format!(
            "{}{}{}",
            prefix(input.parent_index_number, 4),
            prefix(input.index_number, 4),
            input.name
        ),
        ItemKind::Person => input.name.trim_start().to_owned(),
        _ => alphanumeric_sort_name(input.name, options),
    }
}

/// `BaseItem.CreateSortName` with alphanumeric sorting.
fn alphanumeric_sort_name(name: &str, options: &SortOptions<'_>) -> String {
    let mut sortable = name.trim().to_lowercase();
    for word in options.remove_words {
        if let Some(rest) = sortable.strip_prefix(&format!("{word} ")) {
            sortable = rest.to_owned();
        }
        sortable = sortable.replace(&format!(" {word} "), " ");
        if let Some(rest) = sortable.strip_suffix(&format!(" {word}")) {
            sortable = rest.to_owned();
        }
    }
    for character in options.remove_characters {
        sortable = sortable.replace(character.as_str(), "");
    }
    for character in options.replace_characters {
        sortable = sortable.replace(character.as_str(), " ");
    }
    modify_sort_chunks(&sortable)
}

/// `BaseItem.ModifySortChunks`: digit runs shorter than ten are padded
/// with zeros to ten, then diacritics are removed.
#[must_use]
pub fn modify_sort_chunks(name: &str) -> String {
    let mut padded = String::with_capacity(name.len());
    let mut chunk = String::new();
    let mut chunk_is_digits = false;
    for character in name.chars() {
        let is_digit = is_decimal_digit(character);
        if is_digit != chunk_is_digits && !chunk.is_empty() {
            push_chunk(&mut padded, &chunk, chunk_is_digits);
            chunk.clear();
        }
        chunk_is_digits = is_digit;
        chunk.push(character);
    }
    push_chunk(&mut padded, &chunk, chunk_is_digits);
    crate::remove_diacritics(&padded)
}

/// .NET `char.IsDigit`: Unicode category Nd.
fn is_decimal_digit(character: char) -> bool {
    if character.is_ascii() {
        return character.is_ascii_digit();
    }
    let mut buffer = [0; 4];
    DECIMAL_DIGIT.is_match(character.encode_utf8(&mut buffer))
}

fn push_chunk(target: &mut String, chunk: &str, is_digits: bool) {
    let length = chunk.chars().count();
    if is_digits && length < 10 {
        target.extend(std::iter::repeat_n('0', 10 - length));
    }
    target.push_str(chunk);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `BaseItemTests.BaseItem_ModifySortChunks_Valid`.
    #[test]
    fn base_item_modify_sort_chunks_valid() {
        for (input, expected) in [
            ("", ""),
            ("1", "0000000001"),
            ("t", "t"),
            ("test", "test"),
            ("test1", "test0000000001"),
            ("1test 2", "0000000001test 0000000002"),
            ("Ep \u{663}", "Ep 000000000\u{663}"),
        ] {
            assert_eq!(modify_sort_chunks(input), expected, "{input:?}");
        }
    }
}
