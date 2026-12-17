//! Disc folders for badly tagged albums (PLAN P23.8q; ours, beyond
//! Jellyfin). Unmanaged rips often tag each disc as an album of its own:
//! tracks in `Disc 1`/`Disc 2` (or `CD N`, `Disk N`) folders of one album
//! all say disc 1, or none, and their album tags differ only by a "(Disc
//! N)", "[CD N]" or "- Disc N" suffix, so the album takes one disc's name
//! and the discs' tracks interleave. Only where the tags contradict the
//! folders:
//! - the tracks' disc numbers come from their folders when the album's
//!   tags do not tell its disc folders apart (each folder one number of
//!   its own);
//! - the tracks' album tags lose such a suffix when they differ only by
//!   it, so the album is named once (`update_from_children`).
//!
//! Well tagged albums are untouched, and so are locked tracks.

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::collections::HashMap;
use std::collections::HashSet;
use std::path::Path;
use std::sync::LazyLock;

use foxden_core::ItemId;
use foxden_core::ItemKind;
use regex::Regex;

use crate::build::ScannedItem;

/// A disc suffix at the end of an album tag: "(Disc 2)", "[CD2]",
/// "- Disc 2", "Disc 2".
static DISC_SUFFIX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\s*(?:[(\[]\s*(?:disc|disk|cd)\s*\d+\s*[)\]]|[-–:]\s*(?:disc|disk|cd)\s*\d+|\s(?:disc|disk|cd)\s*\d+)\s*$",
    )
    .expect("built-in pattern compiles")
});

/// Applies the rules to the albums among `items`.
pub fn fix_disc_folders(items: &mut [ScannedItem]) {
    let albums: HashSet<ItemId> = items
        .iter()
        .filter(|scanned| scanned.item.kind == ItemKind::MusicAlbum)
        .map(|scanned| scanned.item.id)
        .collect();
    let mut tracks: HashMap<ItemId, Vec<usize>> = HashMap::new();
    for (position, scanned) in items.iter().enumerate() {
        if scanned.item.kind != ItemKind::Audio || scanned.item.is_locked {
            continue;
        }
        if let Some(parent) = scanned
            .ancestors
            .first()
            .filter(|parent| albums.contains(parent))
        {
            tracks.entry(*parent).or_default().push(position);
        }
    }
    for positions in tracks.values() {
        number_discs(items, positions);
        merge_album_names(items, positions);
    }
}

/// The tracks at `positions` (one album's) numbered by their disc
/// folders, when every one is in a disc folder, there are two or more,
/// and the tags do not tell them apart.
fn number_discs(items: &mut [ScannedItem], positions: &[usize]) {
    let mut folders: Vec<(usize, i32)> = Vec::new();
    for &position in positions {
        let number = items[position]
            .item
            .path
            .as_deref()
            .and_then(|path| Path::new(path).parent())
            .and_then(Path::to_str)
            .and_then(foxden_naming::disc_folder_number);
        let Some(number) = number else {
            return;
        };
        folders.push((position, number));
    }
    let mut tagged: BTreeMap<i32, BTreeSet<Option<i32>>> = BTreeMap::new();
    for &(position, number) in &folders {
        tagged
            .entry(number)
            .or_default()
            .insert(items[position].item.parent_index_number);
    }
    if tagged.len() < 2 {
        return;
    }
    let mut own_numbers = BTreeSet::new();
    let mut told_apart = true;
    for tags in tagged.values() {
        match (tags.len(), tags.first()) {
            (1, Some(Some(tag))) => told_apart &= own_numbers.insert(*tag),
            _ => told_apart = false,
        }
    }
    if told_apart {
        return;
    }
    for (position, number) in folders {
        items[position].item.parent_index_number = Some(number);
    }
}

/// The tracks' album tags without a disc suffix, when two or more differ
/// only by it.
fn merge_album_names(items: &mut [ScannedItem], positions: &[usize]) {
    let mut names = BTreeSet::new();
    for &position in positions {
        if let Some(album) = items[position]
            .item
            .audio
            .as_ref()
            .and_then(|audio| audio.album.as_deref())
            .filter(|album| !album.is_empty())
        {
            names.insert(album.to_owned());
        }
    }
    if names.len() < 2 {
        return;
    }
    let stripped: BTreeSet<String> = names
        .iter()
        .map(|name| DISC_SUFFIX.replace(name, "").into_owned())
        .collect();
    let Some(base) = stripped
        .first()
        .filter(|base| stripped.len() == 1 && !base.is_empty())
    else {
        return;
    };
    for &position in positions {
        if let Some(audio) = items[position].item.audio.as_mut()
            && audio
                .album
                .as_deref()
                .is_some_and(|album| !album.is_empty())
        {
            audio.album = Some(base.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use foxden_core::AudioData;
    use foxden_core::Item;
    use foxden_core::PathCase;

    use super::*;

    fn item(kind: ItemKind, path: &str) -> Item {
        let id = ItemId::from_key(kind, path, "/data", PathCase::Sensitive).expect("a type");
        let mut item = Item::new(id, kind, path);
        item.path = Some(path.to_owned());
        item
    }

    /// An album at /m/Splatune with tracks `(folder, disc tag, album tag)`.
    fn album(tracks: &[(&str, Option<i32>, &str)]) -> Vec<ScannedItem> {
        let album = item(ItemKind::MusicAlbum, "/m/Splatune");
        let id = album.id;
        let mut items = vec![ScannedItem::new(album, Vec::new())];
        for (index, (folder, disc, name)) in tracks.iter().enumerate() {
            let path = format!("/m/Splatune/{folder}/{index:02}.flac").replace("//", "/");
            let mut track = item(ItemKind::Audio, &path);
            track.parent_index_number = *disc;
            track.audio = Some(AudioData {
                album: Some((*name).to_owned()),
                ..AudioData::default()
            });
            items.push(ScannedItem::new(track, vec![id]));
        }
        items
    }

    fn discs(items: &[ScannedItem]) -> Vec<Option<i32>> {
        items[1..]
            .iter()
            .map(|scanned| scanned.item.parent_index_number)
            .collect()
    }

    fn names(items: &[ScannedItem]) -> Vec<String> {
        items[1..]
            .iter()
            .filter_map(|scanned| scanned.item.audio.as_ref()?.album.clone())
            .collect()
    }

    #[test]
    fn discs_tagged_alike_take_their_folders() {
        let mut items = album(&[
            ("Disc 1", Some(1), "Splatune (Disc1)"),
            ("Disc 1", Some(1), "Splatune (Disc1)"),
            ("Disc 2", Some(1), "Splatune (Disc2)"),
        ]);
        fix_disc_folders(&mut items);
        assert_eq!(discs(&items), [Some(1), Some(1), Some(2)]);
        assert_eq!(names(&items), ["Splatune", "Splatune", "Splatune"]);
        let mut untagged = album(&[("CD1", None, "A"), ("CD2", None, "A")]);
        fix_disc_folders(&mut untagged);
        assert_eq!(discs(&untagged), [Some(1), Some(2)]);
    }

    #[test]
    fn well_tagged_albums_are_untouched() {
        let mut items = album(&[("Disc 1", Some(1), "Live"), ("Disc 2", Some(2), "Live")]);
        fix_disc_folders(&mut items);
        assert_eq!(discs(&items), [Some(1), Some(2)]);
        // The tags' own numbering, if it tells the folders apart.
        let mut offset = album(&[("Disc 1", Some(3), "Box"), ("Disc 2", Some(4), "Box")]);
        fix_disc_folders(&mut offset);
        assert_eq!(discs(&offset), [Some(3), Some(4)]);
        // Not every track in a disc folder: left alone.
        let mut mixed = album(&[("Disc 1", Some(1), "M"), ("", Some(1), "M")]);
        fix_disc_folders(&mut mixed);
        assert_eq!(discs(&mixed), [Some(1), Some(1)]);
        // One disc folder only.
        let mut single = album(&[("Disc 1", None, "S"), ("Disc 1", None, "S")]);
        fix_disc_folders(&mut single);
        assert_eq!(discs(&single), [None, None]);
    }

    #[test]
    fn album_tags_lose_only_disc_suffixes() {
        for (first, second) in [
            ("Album [CD 1]", "Album [CD 2]"),
            ("Album - Disc 1", "Album - Disc 2"),
            ("Album Disc 1", "Album Disc 2"),
            ("Album", "Album (Disk 2)"),
        ] {
            let mut items = album(&[("", None, first), ("", None, second)]);
            fix_disc_folders(&mut items);
            assert_eq!(names(&items), ["Album", "Album"], "{first} / {second}");
        }
        let mut other = album(&[("", None, "Album (Disc 1)"), ("", None, "Other (Disc 2)")]);
        fix_disc_folders(&mut other);
        assert_eq!(names(&other), ["Album (Disc 1)", "Other (Disc 2)"]);
        let mut one = album(&[("", None, "Album (Disc 1)"), ("", None, "Album (Disc 1)")]);
        fix_disc_folders(&mut one);
        assert_eq!(names(&one), ["Album (Disc 1)", "Album (Disc 1)"], "one tag");
        let mut discotheque = album(&[("", None, "Discotheque"), ("", None, "Discotheque 2")]);
        fix_disc_folders(&mut discotheque);
        assert_eq!(names(&discotheque), ["Discotheque", "Discotheque 2"]);
    }
}
