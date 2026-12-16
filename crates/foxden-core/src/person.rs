//! `Person`: someone credited on an item.

use crate::person_kind::PersonKind;

/// A credited person (Jellyfin `BaseItemPerson` as metadata readers fill
/// it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    pub name: String,
    pub kind: PersonKind,
    /// The character played, or an instrument.
    pub role: Option<String>,
}

impl Person {
    /// A person of `kind` without a role.
    #[must_use]
    pub fn new(name: String, kind: PersonKind) -> Self {
        Self {
            name,
            kind,
            role: None,
        }
    }
}
