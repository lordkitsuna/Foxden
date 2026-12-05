//! Ids of by-name items that live directly in a metadata folder:
//! genres, music genres and studios (`LibraryManager.GetGenreId`,
//! `GetMusicGenreId`, `GetStudioId`). People have their own
//! ([`crate::person_id`]).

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
    by_name_id(ItemKind::Genre, "Genre", name, data_dir, path_case)
}

/// The id of the `MusicGenre` named `name`.
///
/// # Panics
/// Never, as for [`genre_id`].
#[must_use]
pub fn music_genre_id(name: &str, data_dir: &Path, path_case: PathCase) -> ItemId {
    by_name_id(
        ItemKind::MusicGenre,
        "MusicGenre",
        name,
        data_dir,
        path_case,
    )
}

/// The id of the `Studio` named `name`.
///
/// # Panics
/// Never, as for [`genre_id`].
#[must_use]
pub fn studio_id(name: &str, data_dir: &Path, path_case: PathCase) -> ItemId {
    by_name_id(ItemKind::Studio, "Studio", name, data_dir, path_case)
}

/// `GetItemByNameId<T>(T.GetPath(name))`: the id of
/// `<data>/metadata/<folder>/<valid name>`, the name trimmed and without
/// trailing periods.
fn by_name_id(
    kind: ItemKind,
    folder: &str,
    name: &str,
    data_dir: &Path,
    path_case: PathCase,
) -> ItemId {
    let file_name = valid_file_name(name);
    let file_name = file_name.trim().trim_end_matches('.');
    let path = data_dir.join("metadata").join(folder).join(file_name);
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
            studio_id("A24.", data, PathCase::Insensitive),
            studio_id(" A24 ", data, PathCase::Insensitive),
            "trimmed, trailing periods dropped"
        );
    }
}
