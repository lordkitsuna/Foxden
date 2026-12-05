//! Ids of by-name items that live directly in a metadata folder:
//! genres, music genres, studios and artists without a folder
//! (`LibraryManager.GetGenreId`, `GetMusicGenreId`, `GetStudioId`,
//! `MusicArtist.GetPath`). People have their own ([`crate::person_id`]).

use std::path::Path;

use crate::ItemId;
use crate::ItemKind;
use crate::PathCase;
use crate::valid_file_name;

/// The id of the `Genre` named `name`.
///
/// # Panics
/// Never: `Genre` has a .NET type and the path is never empty.
#[must_use]
pub fn genre_id(name: &str, data_dir: &Path, path_case: PathCase) -> ItemId {
    by_name_id(ItemKind::Genre, name, data_dir, path_case)
}

/// The id of the `MusicGenre` named `name`.
///
/// # Panics
/// Never, as for [`genre_id`].
#[must_use]
pub fn music_genre_id(name: &str, data_dir: &Path, path_case: PathCase) -> ItemId {
    by_name_id(ItemKind::MusicGenre, name, data_dir, path_case)
}

/// The id of the `Studio` named `name`.
///
/// # Panics
/// Never, as for [`genre_id`].
#[must_use]
pub fn studio_id(name: &str, data_dir: &Path, path_case: PathCase) -> ItemId {
    by_name_id(ItemKind::Studio, name, data_dir, path_case)
}

/// The id of the by-name `MusicArtist` named `name` (one with no folder
/// in a library), under `<data>/metadata/artists`.
///
/// # Panics
/// Never, as for [`genre_id`].
#[must_use]
pub fn artist_id(name: &str, data_dir: &Path, path_case: PathCase) -> ItemId {
    by_name_id(ItemKind::MusicArtist, name, data_dir, path_case)
}

/// The id of the `Year` item for `year`.
///
/// # Panics
/// Never, as for [`genre_id`].
#[must_use]
pub fn year_id(year: i32, data_dir: &Path, path_case: PathCase) -> ItemId {
    by_name_id(ItemKind::Year, &year.to_string(), data_dir, path_case)
}

/// The metadata path of a by-name item of `kind` named `name` (people
/// under their first letter or digit).
#[must_use]
pub fn by_name_path(kind: ItemKind, name: &str, data_dir: &Path) -> Option<std::path::PathBuf> {
    let folder = match kind {
        ItemKind::Genre => "Genre",
        ItemKind::MusicGenre => "MusicGenre",
        ItemKind::Studio => "Studio",
        ItemKind::MusicArtist => "artists",
        ItemKind::Person => "People",
        ItemKind::Year => "Year",
        _ => return None,
    };
    let file_name = valid_file_name(name);
    let file_name = file_name.trim().trim_end_matches('.');
    let mut path = data_dir.join("metadata").join(folder);
    if kind == ItemKind::Person
        && let Some(first) = file_name
            .chars()
            .find(|character| character.is_alphanumeric())
    {
        path.push(first.to_string());
    }
    path.push(file_name);
    Some(path)
}

/// `GetItemByNameId<T>(T.GetPath(name))`: the id of the item's
/// metadata path.
///
/// # Panics
/// `kind` is not a by-name kind (a bug in this module).
fn by_name_id(kind: ItemKind, name: &str, data_dir: &Path, path_case: PathCase) -> ItemId {
    let path = by_name_path(kind, name, data_dir).expect("a by-name kind");
    ItemId::from_key(
        kind,
        &path.to_string_lossy(),
        &data_dir.to_string_lossy(),
        path_case,
    )
    .expect("by-name kinds have a .NET type and the path is not empty")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_follow_the_metadata_path() {
        let data = Path::new("/var/lib/jellyfin");
        let genre = genre_id("Sci-Fi", data, PathCase::Insensitive);
        let expected = ItemId::from_key(
            ItemKind::Genre,
            "/var/lib/jellyfin/metadata/Genre/Sci-Fi",
            "/var/lib/jellyfin",
            PathCase::Insensitive,
        )
        .expect("Genre has a type");
        assert_eq!(genre, expected);
        assert_eq!(
            genre_id("sci-fi", data, PathCase::Insensitive),
            genre,
            "names differing in case share an id"
        );
        assert_ne!(
            genre_id("sci-fi", data, PathCase::Sensitive),
            genre,
            "unless ids are case-sensitive"
        );
        assert_ne!(
            music_genre_id("Sci-Fi", data, PathCase::Insensitive),
            genre,
            "music genres are another kind"
        );
        assert_eq!(
            by_name_path(ItemKind::Person, "Al Pacino", data),
            Some(data.join("metadata/People/A/Al Pacino"))
        );
        assert_eq!(
            ItemId::from_key(
                ItemKind::Person,
                "/var/lib/jellyfin/metadata/People/A/Al Pacino",
                "/var/lib/jellyfin",
                PathCase::Insensitive
            ),
            Some(crate::person_id("Al Pacino", data, PathCase::Insensitive)),
            "the path a person's id comes from"
        );
        assert_eq!(by_name_path(ItemKind::Movie, "x", data), None);
        assert_ne!(
            artist_id("Can", data, PathCase::Insensitive),
            genre_id("Can", data, PathCase::Insensitive)
        );
        assert_eq!(
            studio_id("A24.", data, PathCase::Insensitive),
            studio_id(" A24 ", data, PathCase::Insensitive),
            "trimmed, trailing periods dropped"
        );
    }
}
