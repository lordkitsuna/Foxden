//! `refresh_by_name_items`: after scans, an item for every genre, music
//! genre, studio, person and artist name in use, as Jellyfin's
//! `GenresValidator`, `MusicGenresValidator`, `StudiosValidator`,
//! `PeopleValidator` and `ArtistsValidator` keep them; unused ones go.

use std::collections::HashMap;
use std::collections::HashSet;
use std::path::Path;

use chrono::DateTime;
use chrono::Utc;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::PathCase;
use foxden_core::ProviderIds;
use foxden_core::SortInput;
use foxden_core::SortOptions;
use foxden_db::ByNameItem;
use foxden_db::ByNameNames;
use foxden_db::Database;

use crate::LibraryError;
use crate::build::SortSettings;

/// What by-name items depend on.
#[derive(Debug, Clone, Copy)]
pub struct ByNameSettings<'a> {
    /// Program data; by-name items live under its `metadata` folder.
    pub data_dir: &'a Path,
    /// Case of by-name ids (`EnableNormalizedItemByNameIds` on: ignored).
    pub path_case: PathCase,
    pub sort: &'a SortSettings,
    /// When new items are created.
    pub now: DateTime<Utc>,
}

/// What a refresh changed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ByNameReport {
    pub created: usize,
    pub removed: u64,
    /// People given a photo from their credits.
    pub person_photos: u64,
}

/// Creates the missing by-name items and removes unlocked ones no item
/// uses any more. Existing items are left as they are, so a refresh with
/// nothing new writes nothing. An artist name that a library artist
/// folder carries gets no by-name item (`CreateItemByName` prefers the
/// folder).
/// People without a primary image then take the first photo URL their
/// credits carry (`UpdatePeople`).
///
/// # Errors
/// The database fails.
pub async fn refresh_by_name_items(
    database: &Database,
    settings: &ByNameSettings<'_>,
) -> Result<ByNameReport, LibraryError> {
    let repository = database.items();
    let names = repository.by_name_names().await?;
    let stored = repository.by_name_items().await?;
    let wanted = wanted_names(&names, &stored, settings);
    let existing: HashSet<ItemId> = stored.iter().map(|item| item.id).collect();
    // Only the missing ones are built: most names have their item.
    let mut missing: Vec<Item> = Vec::new();
    for (id, name) in &wanted {
        if !existing.contains(id) {
            missing.push(by_name_item(name.kind, *id, name.name, settings));
        }
    }
    repository.save_many(&missing).await?;
    let dead: Vec<ItemId> = stored
        .iter()
        .filter(|item| is_by_name(item) && !item.is_locked && !wanted.contains_key(&item.id))
        .map(|item| item.id)
        .collect();
    let removed = repository.delete_many(&dead).await?;
    let person_photos = repository.set_missing_person_photos(settings.now).await?;
    Ok(ByNameReport {
        created: missing.len(),
        removed,
        person_photos,
    })
}

/// A by-name item the names call for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WantedName<'a> {
    kind: ItemKind,
    name: &'a str,
}

/// The by-name items the names call for, by id (names that differ only
/// in case share one when ids ignore case; the first name wins).
fn wanted_names<'a>(
    names: &'a ByNameNames,
    stored: &[ByNameItem],
    settings: &ByNameSettings<'_>,
) -> HashMap<ItemId, WantedName<'a>> {
    let folder_artists: HashSet<&str> = stored
        .iter()
        .filter(|item| item.kind == ItemKind::MusicArtist && !item.by_name)
        .map(|item| item.name.as_str())
        .collect();
    let lists: [(ItemKind, &[String]); 4] = [
        (ItemKind::Genre, &names.genres),
        (ItemKind::MusicGenre, &names.music_genres),
        (ItemKind::Studio, &names.studios),
        (ItemKind::MusicArtist, &names.artists),
    ];
    let mut wanted = HashMap::new();
    for (kind, list) in lists {
        for name in list {
            if name.trim().is_empty()
                || (kind == ItemKind::MusicArtist && folder_artists.contains(name.as_str()))
            {
                continue;
            }
            wanted
                .entry(by_name_id(kind, name, settings))
                .or_insert(WantedName { kind, name });
        }
    }
    // People keep the id their name was stored with.
    for person in &names.people {
        if !person.name.trim().is_empty() {
            wanted.entry(person.id).or_insert(WantedName {
                kind: ItemKind::Person,
                name: &person.name,
            });
        }
    }
    wanted
}

/// The id of a by-name item of `kind` (not a person) named `name`.
fn by_name_id(kind: ItemKind, name: &str, settings: &ByNameSettings<'_>) -> ItemId {
    let data_dir = settings.data_dir;
    let case = settings.path_case;
    match kind {
        ItemKind::Genre => foxden_core::genre_id(name, data_dir, case),
        ItemKind::MusicGenre => foxden_core::music_genre_id(name, data_dir, case),
        ItemKind::Studio => foxden_core::studio_id(name, data_dir, case),
        _ => foxden_core::artist_id(name, data_dir, case),
    }
}

/// A new by-name item with id `id`.
fn by_name_item(kind: ItemKind, id: ItemId, name: &str, settings: &ByNameSettings<'_>) -> Item {
    let data_dir = settings.data_dir;
    let mut item = Item::new(id, kind, name);
    item.path = foxden_core::by_name_path(kind, name, data_dir)
        .map(|path| path.to_string_lossy().into_owned());
    item.is_folder = kind == ItemKind::MusicArtist;
    item.dates.date_created = settings.now;
    item.dates.date_modified = settings.now;
    let sort = SortOptions {
        remove_words: &settings.sort.remove_words,
        remove_characters: &settings.sort.remove_characters,
        replace_characters: &settings.sort.replace_characters,
    };
    let input = SortInput {
        kind,
        name,
        forced: None,
        parent_index_number: None,
        index_number: None,
    };
    item.names.sort_name = foxden_core::sort_name(&input, &sort);
    if kind == ItemKind::MusicArtist {
        let keys = foxden_core::artist_user_data_keys(id, name, &ProviderIds::default());
        item.user_data_key = keys.into_iter().next().unwrap_or_else(|| id.to_string());
        item.presentation_unique_key = Some(foxden_core::artist_presentation_key(name));
    } else {
        item.presentation_unique_key = Some(foxden_core::base_presentation_key(id));
    }
    item
}

/// Kinds only the refresh manages: not artists with a library folder.
fn is_by_name(item: &ByNameItem) -> bool {
    item.kind != ItemKind::MusicArtist || item.by_name
}

#[cfg(test)]
mod tests {
    use super::*;

    use foxden_db::PersonName;

    fn settings(sort: &SortSettings) -> ByNameSettings<'_> {
        ByNameSettings {
            data_dir: Path::new("/data"),
            path_case: PathCase::Insensitive,
            sort,
            now: Utc::now(),
        }
    }

    /// The items `wanted_names` calls for, built, by id.
    fn built(
        names: &ByNameNames,
        stored: &[ByNameItem],
        settings: &ByNameSettings<'_>,
    ) -> HashMap<ItemId, Item> {
        let mut items = HashMap::new();
        for (id, name) in wanted_names(names, stored, settings) {
            let item = by_name_item(name.kind, id, name.name, settings);
            assert_eq!(item.id, id, "built with the id it is wanted under");
            items.insert(id, item);
        }
        items
    }

    /// Stored with an id no setting would give now.
    fn al_pacino() -> PersonName {
        PersonName {
            id: ItemId::from_uuid(uuid::Uuid::from_u128(7)),
            name: "Al Pacino".to_owned(),
        }
    }

    #[test]
    fn names_become_items_once() {
        let sort = SortSettings::default();
        let settings = settings(&sort);
        let names = ByNameNames {
            genres: vec!["Drama".to_owned(), "drama".to_owned(), " ".to_owned()],
            music_genres: vec!["Drama".to_owned()],
            studios: vec!["A24".to_owned()],
            artists: vec!["Can".to_owned(), "Neu!".to_owned()],
            people: vec![al_pacino()],
        };
        let folder_can = ByNameItem {
            id: ItemId::from_key(
                ItemKind::MusicArtist,
                "/music/Can",
                "/data",
                PathCase::Insensitive,
            )
            .expect("artist"),
            kind: ItemKind::MusicArtist,
            name: "Can".to_owned(),
            is_locked: false,
            by_name: false,
        };
        let wanted = built(&names, std::slice::from_ref(&folder_can), &settings);
        let mut kinds: Vec<(&str, String)> = wanted
            .values()
            .map(|item| (item.kind.as_str(), item.names.name.clone()))
            .collect();
        kinds.sort();
        assert_eq!(
            kinds,
            [
                ("Genre", "Drama".to_owned()),
                ("MusicArtist", "Neu!".to_owned()),
                ("MusicGenre", "Drama".to_owned()),
                ("Person", "Al Pacino".to_owned()),
                ("Studio", "A24".to_owned()),
            ],
            "one genre for both cases, none for blanks or a folder artist"
        );
        assert!(is_by_name(&ByNameItem {
            by_name: true,
            ..folder_can.clone()
        }));
        assert!(!is_by_name(&folder_can), "library artists stay");
    }

    #[test]
    fn by_name_items_have_paths_and_keys() {
        let sort = SortSettings::default();
        let settings = settings(&sort);
        let names = ByNameNames {
            artists: vec!["Neu!".to_owned()],
            people: vec![al_pacino()],
            ..ByNameNames::default()
        };
        let wanted = built(&names, &[], &settings);
        let person = wanted
            .values()
            .find(|item| item.kind == ItemKind::Person)
            .expect("a person");
        assert_eq!(person.id, al_pacino().id, "the stored id");
        assert_eq!(
            person.path.as_deref(),
            Some("/data/metadata/People/A/Al Pacino")
        );
        assert!(!person.is_folder, "people are not folders");
        let artist = wanted
            .values()
            .find(|item| item.kind == ItemKind::MusicArtist)
            .expect("an artist");
        assert!(artist.is_folder, "artists are folders");
        assert_eq!(
            artist.presentation_unique_key.as_deref(),
            Some("Artist-Neu!")
        );
    }
}
