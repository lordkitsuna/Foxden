//! `ItemId`: a library item's id, derived from its path as Jellyfin does.

use core::fmt;

use md5::Digest;
use md5::Md5;
use uuid::Uuid;

use crate::ItemKind;

/// Whether item ids distinguish paths that differ only in case (Jellyfin
/// `EnableCaseSensitiveItemIds`, default on).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PathCase {
    /// The path is hashed as is.
    #[default]
    Sensitive,
    /// The path is lowercased first.
    Insensitive,
}

impl PathCase {
    /// `Sensitive` when `sensitive`, else `Insensitive`.
    #[must_use]
    pub const fn from_sensitive(sensitive: bool) -> Self {
        if sensitive {
            Self::Sensitive
        } else {
            Self::Insensitive
        }
    }
}

/// A library item id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ItemId(Uuid);

impl ItemId {
    /// Wraps a stored id.
    #[must_use]
    pub const fn from_uuid(id: Uuid) -> Self {
        Self(id)
    }

    /// The id as a `Uuid`.
    #[must_use]
    pub const fn as_uuid(self) -> Uuid {
        self.0
    }

    /// The id Jellyfin gives an item of `kind` at `key` (usually its path),
    /// `LibraryManager.GetNewItemId`: a key under `program_data_path` is
    /// made relative with `\` separators, lowercased when `case` is
    /// insensitive, prefixed with the kind's .NET type name, and hashed as
    /// MD5 of its UTF-16LE bytes read as a .NET `Guid`. `None` for kinds
    /// without a .NET type or an empty key.
    #[must_use]
    pub fn from_key(
        kind: ItemKind,
        key: &str,
        program_data_path: &str,
        case: PathCase,
    ) -> Option<Self> {
        let type_name = kind.dotnet_type_name()?;
        if key.is_empty() {
            return None;
        }
        let mut key = match key.strip_prefix(program_data_path) {
            Some(relative) if !program_data_path.is_empty() => {
                relative.trim_start_matches(['/', '\\']).replace('/', "\\")
            }
            _ => key.to_owned(),
        };
        if case == PathCase::Insensitive {
            key = key.to_lowercase();
        }
        Some(Self(md5_guid(&format!("{type_name}{key}"))))
    }
}

/// .NET `string.GetMD5()` (`BaseExtensions`): MD5 of the UTF-16LE bytes,
/// read as a .NET `Guid` (little-endian fields).
#[must_use]
pub fn md5_guid(text: &str) -> Uuid {
    let mut bytes = Vec::with_capacity(text.len() * 2);
    for unit in text.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    let digest: [u8; 16] = Md5::digest(&bytes).into();
    Uuid::from_bytes_le(digest)
}

impl From<Uuid> for ItemId {
    fn from(id: Uuid) -> Self {
        Self::from_uuid(id)
    }
}

impl fmt::Display for ItemId {
    /// Jellyfin's "N" format: 32 lowercase hex digits.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0.simple())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Vectors computed with Python's hashlib/uuid from the same algorithm:
    // uuid.UUID(bytes_le=md5((type_name + key).encode("utf-16-le"))).
    #[test]
    fn matches_jellyfin_ids() {
        let movie = ItemId::from_key(
            ItemKind::Movie,
            "/mnt/media/movies/heat (1995)/heat (1995).mkv",
            "/config",
            PathCase::Sensitive,
        )
        .unwrap();
        assert_eq!(movie.to_string(), "a2792b40ae1fdc6158115b5a047547ce");
        let series = ItemId::from_key(
            ItemKind::Series,
            "/mnt/media/tv/The Expanse",
            "/config",
            PathCase::Insensitive,
        )
        .unwrap();
        assert_eq!(series.to_string(), "17a4502dbf9519e3555bf0a14f23c425");
    }

    #[test]
    fn program_data_paths_are_made_relative() {
        let absolute = ItemId::from_key(
            ItemKind::Folder,
            "/config/root/default",
            "/config",
            PathCase::Sensitive,
        );
        let relative = ItemId::from_key(
            ItemKind::Folder,
            "root\\default",
            "/elsewhere",
            PathCase::Sensitive,
        );
        assert_eq!(absolute, relative);
    }

    #[test]
    fn kinds_without_a_type_and_empty_keys_have_no_id() {
        assert_eq!(
            ItemId::from_key(ItemKind::TvProgram, "/x", "", PathCase::Sensitive),
            None
        );
        assert_eq!(
            ItemId::from_key(ItemKind::Movie, "", "", PathCase::Sensitive),
            None
        );
    }
}
