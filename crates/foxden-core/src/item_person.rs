//! `ItemPerson`: a person credited on a stored item, and Jellyfin's
//! by-name person ids.

use std::path::Path;

use crate::ItemId;
use crate::ItemKind;
use crate::PathCase;
use crate::PersonKind;

/// `ManagedFileSystem._invalidPathCharacters` (with the control
/// characters below U+0020).
const INVALID_NAME_CHARACTERS: &[char] = &['"', '<', '>', '|', ':', '*', '?', '\\', '/'];

/// A credit on an item, in list order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemPerson {
    /// The `Person` item id ([`person_id`]).
    pub id: ItemId,
    pub name: String,
    pub kind: PersonKind,
    /// The character played, or an instrument.
    pub role: Option<String>,
    pub sort_order: Option<i32>,
    /// A photo URL from the NFO (`<thumb>`).
    pub image_url: Option<String>,
}

/// `ManagedFileSystem.GetValidFilename`: characters a file name cannot
/// hold (and control characters) become spaces.
#[must_use]
pub fn valid_file_name(name: &str) -> String {
    name.chars()
        .map(|character| {
            if u32::from(character) < 0x20 || INVALID_NAME_CHARACTERS.contains(&character) {
                ' '
            } else {
                character
            }
        })
        .collect()
}

/// Jellyfin's id of the `Person` named `name`: the id of
/// `<data>/metadata/People/<first letter or digit>/<name>`
/// (`Person.GetPath`, `GetItemByNameId`). `path_case` is the server's
/// `EnableNormalizedItemByNameIds` (on: case-insensitive).
///
/// # Panics
/// Never: `Person` has a .NET type and the path is never empty.
#[must_use]
pub fn person_id(name: &str, data_dir: &Path, path_case: PathCase) -> ItemId {
    let file_name = valid_file_name(name);
    let file_name = file_name.trim().trim_end_matches('.');
    let mut path = data_dir.join("metadata").join("People");
    if let Some(first) = file_name
        .chars()
        .find(|character| character.is_alphanumeric())
    {
        path.push(first.to_string());
    }
    path.push(file_name);
    ItemId::from_key(
        ItemKind::Person,
        &path.to_string_lossy(),
        &data_dir.to_string_lossy(),
        path_case,
    )
    .expect("Person has a .NET type and the path is not empty")
}
