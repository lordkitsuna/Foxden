//! `ItemRows`: Jellyfin's `BaseItems` with their provider ids, locked
//! fields and people, as items shaped like a scan here makes them: a
//! library's items hang under its `CollectionFolder` (Jellyfin puts them
//! under the media folder's own `Folder`, which is left out), ancestors
//! follow from the parents (the user root folder is put under the root,
//! as here), and user data keys are computed as a scan
//! computes them. Names, sort names and presentation keys stay as stored.

use std::collections::BTreeMap;
use std::collections::HashMap;
use std::collections::HashSet;
use std::path::Path;

use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::ItemLinks;
use foxden_core::ItemPerson;
use foxden_core::MetadataField;
use foxden_core::PathCase;
use foxden_core::PersonKind;
use foxden_db::ItemAncestors;
use serde_json::Value;
use uuid::Uuid;

use crate::import_error::ImportError;
use crate::item_ids::ItemIds;
use crate::item_ids::ItemMove;
use crate::jellyfin_source::JellyfinSource;
use crate::jellyfin_source::PLACEHOLDER_ID;
use crate::source_item::SourceItem;
use crate::source_values;

/// `MetadataField` by stored integer.
const METADATA_FIELDS: &[&str] = &[
    "Cast",
    "Genres",
    "ProductionLocations",
    "Studios",
    "Tags",
    "Name",
    "Overview",
    "Runtime",
    "OfficialRating",
];

/// Types Jellyfin stores that are made on request here.
const NOT_STORED: &[&str] = &["MediaBrowser.Controller.Entities.UserView"];

/// Kinds this server does not keep (ADR 0068): books and photos.
const LEFT_OUT: &[ItemKind] = &[
    ItemKind::Book,
    ItemKind::AudioBook,
    ItemKind::Photo,
    ItemKind::PhotoAlbum,
];

/// The items to store, and what was left out.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ItemRows {
    /// Each item after its parent, owner, series and season.
    pub items: Vec<Item>,
    pub ancestors: Vec<ItemAncestors>,
    /// Jellyfin's ids with ours.
    pub ids: ItemIds,
    pub notes: Vec<String>,
}

impl ItemRows {
    /// Reads the items of `source`, their paths mapped into `data_dir`
    /// (this server's program data folder).
    ///
    /// # Errors
    /// A query fails or a value is not as Jellyfin stores it.
    pub(crate) fn read(source: &JellyfinSource, data_dir: &Path) -> Result<Self, ImportError> {
        let stored = source_values::rows(
            source.connection(),
            "reading items",
            "SELECT * FROM BaseItems",
            SourceItem::read,
        )?;
        let mut notes = Vec::new();
        let kinds = item_kinds(&stored, &mut notes)?;
        let stand_ins = stand_ins(&stored)?;
        let target = source.target_paths(data_dir);
        let mut providers = read_providers(source)?;
        let mut locked = read_locked_fields(source)?;
        let mut people = read_people(source, &stored, data_dir)?;
        let program_data = data_dir.to_string_lossy();
        let mut ids = ItemIds::default();
        let mut items = Vec::new();
        for source_item in &stored {
            let id = source_values::guid(&source_item.id)?;
            let Some(kind) = kinds.get(&id).copied() else {
                continue;
            };
            if stand_ins.contains_key(&id) {
                continue;
            }
            let mut item = source_item.to_item(kind, &target)?;
            item.id = ids.insert(&ItemMove {
                kind,
                jellyfin_id: item.id,
                stored_path: source_item.stored_path(),
                stored_program_data: source.stored_program_data(),
                path: item.path.as_deref(),
                program_data: &program_data,
            });
            set_links(&mut item, source_item, &kinds, &stand_ins)?;
            for provider in providers.remove(&id).unwrap_or_default() {
                item.provider_ids.set(&provider.provider, &provider.value);
            }
            item.metadata.locked_fields = locked.remove(&id).unwrap_or_default();
            item.people = people.remove(&id).unwrap_or_default();
            items.push(item);
        }
        follow_moves(&mut items, &ids);
        leave_out_uncredited_people(&mut items, &mut ids);
        attach_user_root(&mut items);
        foxden_library::build::assign_user_data_keys(&mut items);
        let ancestors = ancestors(&items);
        let items = in_link_order(items);
        Ok(Self {
            items,
            ancestors,
            ids,
            notes,
        })
    }
}

/// Each stored item's kind; the placeholder, items made on request here,
/// books and photos, and types this server does not know are left out
/// (the last two noted).
fn item_kinds(
    stored: &[SourceItem],
    notes: &mut Vec<String>,
) -> Result<HashMap<Uuid, ItemKind>, ImportError> {
    let mut by_name: HashMap<&str, ItemKind> = HashMap::new();
    for kind in ItemKind::ALL {
        if let Some(name) = kind.dotnet_type_name() {
            by_name.insert(name, *kind);
        }
    }
    let mut unknown: BTreeMap<&str, usize> = BTreeMap::new();
    let mut left_out: BTreeMap<&str, usize> = BTreeMap::new();
    let mut kinds = HashMap::new();
    for item in stored {
        if item.id == PLACEHOLDER_ID || NOT_STORED.contains(&item.type_name.as_str()) {
            continue;
        }
        match by_name.get(item.type_name.as_str()) {
            Some(kind) if LEFT_OUT.contains(kind) => {
                *left_out.entry(kind.as_str()).or_default() += 1;
            }
            Some(kind) => {
                kinds.insert(source_values::guid(&item.id)?, *kind);
            }
            None => *unknown.entry(item.type_name.as_str()).or_default() += 1,
        }
    }
    for (type_name, count) in unknown {
        notes.push(format!(
            "{count} items of type {type_name} are not imported"
        ));
    }
    for (kind, count) in left_out {
        notes.push(format!(
            "{count} {kind} items are not imported: this server keeps no books or photos"
        ));
    }
    Ok(kinds)
}

/// The left-out items others link to, each with the item that takes
/// its place in links: a library's media folder its `CollectionFolder`,
/// a photo album (which can hold videos) its own parent.
fn stand_ins(stored: &[SourceItem]) -> Result<HashMap<Uuid, Uuid>, ImportError> {
    let mut stand_ins = library_root_folders(stored)?;
    for item in stored {
        if item.type_name != "MediaBrowser.Controller.Entities.PhotoAlbum" {
            continue;
        }
        let id = source_values::guid(&item.id)?;
        if let Some(parent) = item.links()?.parent {
            stand_ins.insert(id, parent);
        }
    }
    // Nested albums end at the first item kept, or a media folder's
    // library; a cycle in a broken database ends anywhere.
    let ids: Vec<Uuid> = stand_ins.keys().copied().collect();
    for id in ids {
        let mut target = stand_ins[&id];
        for _ in 0..stand_ins.len() {
            match stand_ins.get(&target) {
                Some(next) => target = *next,
                None => break,
            }
        }
        stand_ins.insert(id, target);
    }
    Ok(stand_ins)
}

/// The `Folder` items of the libraries' media folders, each with its
/// library's `CollectionFolder` (from the collection folder's stored
/// `PhysicalFolderIds`).
fn library_root_folders(stored: &[SourceItem]) -> Result<HashMap<Uuid, Uuid>, ImportError> {
    let mut folders = HashMap::new();
    for item in stored {
        if item.type_name != "MediaBrowser.Controller.Entities.CollectionFolder" {
            continue;
        }
        let Some(data) = item.data.as_deref() else {
            continue;
        };
        let data: Value = serde_json::from_str(data).map_err(|error| {
            ImportError::Unsupported(format!("item {}'s Data is not JSON: {error}", item.id))
        })?;
        let library = source_values::guid(&item.id)?;
        let ids = data
            .get("PhysicalFolderIds")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default();
        for id in ids {
            let Some(id) = id.as_str() else {
                continue;
            };
            folders.insert(source_values::guid(id)?, library);
        }
    }
    Ok(folders)
}

/// The item's links as a scan here sets them: a library media folder
/// becomes its collection folder, a link to an item left out is dropped,
/// and a collection folder is its own top parent.
fn set_links(
    item: &mut Item,
    source_item: &SourceItem,
    kinds: &HashMap<Uuid, ItemKind>,
    stand_ins: &HashMap<Uuid, Uuid>,
) -> Result<(), ImportError> {
    let stored = source_item.links()?;
    let link = |id: Option<Uuid>| {
        let id = id?;
        let id = stand_ins.get(&id).copied().unwrap_or(id);
        kinds.contains_key(&id).then(|| ItemId::from_uuid(id))
    };
    let links = &mut item.links;
    links.parent_id = link(stored.parent);
    links.top_parent_id = link(stored.top_parent);
    links.owner_id = link(stored.owner);
    links.series_id = link(stored.series);
    links.season_id = link(stored.season);
    if item.kind == ItemKind::CollectionFolder {
        links.top_parent_id = Some(item.id);
    }
    Ok(())
}

/// Links and presentation keys made with Jellyfin's ids of moved items
/// made with ours (a movie's key is its id, a season's its series' key
/// and number).
fn follow_moves(items: &mut [Item], ids: &ItemIds) {
    let keys: HashMap<String, String> = ids
        .moved()
        .map(|(jellyfin, ours)| {
            let key = |id: ItemId| id.as_uuid().simple().to_string();
            (key(jellyfin), key(ours))
        })
        .collect();
    if keys.is_empty() {
        return;
    }
    for item in items {
        follow_links(&mut item.links, ids);
        for person in &mut item.people {
            person.id = ids.follow(person.id);
        }
        for key in [
            &mut item.presentation_unique_key,
            &mut item.series_presentation_unique_key,
        ] {
            if let Some(text) = key.as_mut() {
                follow_key(text, &keys);
            }
        }
    }
}

fn follow_links(links: &mut ItemLinks, ids: &ItemIds) {
    for link in [
        &mut links.parent_id,
        &mut links.top_parent_id,
        &mut links.owner_id,
        &mut links.series_id,
        &mut links.season_id,
    ] {
        if let Some(id) = *link {
            *link = Some(ids.follow(id));
        }
    }
}

/// `key` with a moved item's id at its start replaced.
fn follow_key(key: &mut String, keys: &HashMap<String, String>) {
    let start = key.split('-').next().unwrap_or_default();
    if let Some(ours) = keys.get(start) {
        *key = format!("{ours}{}", &key[start.len()..]);
    }
}

/// Leaves out people no imported item credits (Jellyfin keeps such
/// `Person` items, for music artists among others; a scan here removes
/// them).
fn leave_out_uncredited_people(items: &mut Vec<Item>, ids: &mut ItemIds) {
    let credited: HashSet<ItemId> = items
        .iter()
        .flat_map(|item| item.people.iter().map(|person| person.id))
        .collect();
    items.retain(|item| {
        let keep = item.kind != ItemKind::Person || credited.contains(&item.id);
        if !keep {
            ids.remove_ours(item.id);
        }
        keep
    });
}

/// Puts the user root folder ("Media Folders") under the root folder, as
/// a scan here does (Jellyfin stores it without a parent).
fn attach_user_root(items: &mut [Item]) {
    let Some(root) = items
        .iter()
        .find(|item| item.kind == ItemKind::AggregateFolder)
        .map(|item| item.id)
    else {
        return;
    };
    for item in items.iter_mut() {
        if item.kind == ItemKind::UserRootFolder && item.links.parent_id.is_none() {
            item.links.parent_id = Some(root);
        }
    }
}

/// Each item's ancestors, parent first, following the parent links.
fn ancestors(items: &[Item]) -> Vec<ItemAncestors> {
    let parents: HashMap<ItemId, ItemId> = items
        .iter()
        .filter_map(|item| Some((item.id, item.links.parent_id?)))
        .collect();
    let mut all = Vec::with_capacity(items.len());
    for item in items {
        let mut chain = Vec::new();
        let mut next = parents.get(&item.id).copied();
        while let Some(parent) = next {
            if parent == item.id || chain.contains(&parent) {
                break;
            }
            chain.push(parent);
            next = parents.get(&parent).copied();
        }
        all.push(ItemAncestors {
            item: item.id,
            ancestors: chain,
        });
    }
    all
}

/// `items` ordered so every item comes after the items it links to (its
/// parent, top parent, owner, series and season), for saving in batches:
/// each item's rank is one more than the highest rank among them, and
/// items of a rank keep their order. Depth alone does not do: an extra
/// or alternate version has an owner but no parent, and a loose
/// episode's virtual season is as deep as the episode.
fn in_link_order(items: Vec<Item>) -> Vec<Item> {
    let positions: HashMap<ItemId, usize> = items
        .iter()
        .enumerate()
        .map(|(position, item)| (item.id, position))
        .collect();
    let targets: Vec<Vec<usize>> = items
        .iter()
        .map(|item| link_targets(item, &positions))
        .collect();
    let mut ranks: Vec<Option<usize>> = vec![None; items.len()];
    let mut on_path = vec![false; items.len()];
    for start in 0..items.len() {
        rank_from(start, &targets, &mut ranks, &mut on_path);
    }
    let mut ranked: Vec<(usize, Item)> = Vec::with_capacity(items.len());
    for (rank, item) in ranks.into_iter().zip(items) {
        ranked.push((rank.expect("every item is ranked"), item));
    }
    ranked.sort_by_key(|(rank, _)| *rank);
    ranked.into_iter().map(|(_, item)| item).collect()
}

/// The positions of the imported items `item` links to, itself aside (a
/// collection folder is its own top parent).
fn link_targets(item: &Item, positions: &HashMap<ItemId, usize>) -> Vec<usize> {
    let links = &item.links;
    let mut targets = Vec::new();
    for link in [
        links.parent_id,
        links.top_parent_id,
        links.owner_id,
        links.series_id,
        links.season_id,
    ]
    .into_iter()
    .flatten()
    {
        if link != item.id
            && let Some(position) = positions.get(&link)
        {
            targets.push(*position);
        }
    }
    targets
}

/// Ranks `start` and, first, the items it links to, depth first without
/// recursion; a link back into the chain being ranked (a cycle) is not
/// counted.
fn rank_from(
    start: usize,
    targets: &[Vec<usize>],
    ranks: &mut [Option<usize>],
    on_path: &mut [bool],
) {
    if ranks[start].is_some() {
        return;
    }
    let mut stack = vec![start];
    on_path[start] = true;
    while let Some(&current) = stack.last() {
        let unranked = targets[current]
            .iter()
            .copied()
            .find(|target| ranks[*target].is_none() && !on_path[*target]);
        if let Some(next) = unranked {
            on_path[next] = true;
            stack.push(next);
            continue;
        }
        let highest = targets[current]
            .iter()
            .filter_map(|target| ranks[*target])
            .max();
        ranks[current] = Some(highest.map_or(0, |rank| rank + 1));
        on_path[current] = false;
        stack.pop();
    }
}

/// A `BaseItemProviders` row.
struct Provider {
    item_id: String,
    provider: String,
    value: String,
}

/// `BaseItemProviders` by item.
fn read_providers(source: &JellyfinSource) -> Result<HashMap<Uuid, Vec<Provider>>, ImportError> {
    let stored = source_values::rows(
        source.connection(),
        "reading provider ids",
        "SELECT ItemId, ProviderId, ProviderValue FROM BaseItemProviders",
        |row| {
            Ok(Provider {
                item_id: row.get("ItemId")?,
                provider: row.get("ProviderId")?,
                value: row.get("ProviderValue")?,
            })
        },
    )?;
    let mut providers: HashMap<Uuid, Vec<Provider>> = HashMap::new();
    for provider in stored {
        providers
            .entry(source_values::guid(&provider.item_id)?)
            .or_default()
            .push(provider);
    }
    Ok(providers)
}

/// `BaseItemMetadataFields` by item.
fn read_locked_fields(
    source: &JellyfinSource,
) -> Result<HashMap<Uuid, Vec<MetadataField>>, ImportError> {
    struct Locked {
        field: i64,
        item_id: String,
    }
    let stored = source_values::rows(
        source.connection(),
        "reading locked fields",
        "SELECT Id, ItemId FROM BaseItemMetadataFields ORDER BY Id",
        |row| {
            Ok(Locked {
                field: row.get("Id")?,
                item_id: row.get("ItemId")?,
            })
        },
    )?;
    let mut locked: HashMap<Uuid, Vec<MetadataField>> = HashMap::new();
    for entry in stored {
        let name = source_values::enum_name("MetadataField", METADATA_FIELDS, entry.field)?;
        let field: MetadataField = name.parse().map_err(|_| {
            ImportError::Unsupported(format!("the locked field {name} is not known"))
        })?;
        locked
            .entry(source_values::guid(&entry.item_id)?)
            .or_default()
            .push(field);
    }
    Ok(locked)
}

/// Each item's people in list order (`Peoples` and
/// `PeopleBaseItemMap`), with the id of the person's item.
fn read_people(
    source: &JellyfinSource,
    stored_items: &[SourceItem],
    data_dir: &Path,
) -> Result<HashMap<Uuid, Vec<ItemPerson>>, ImportError> {
    struct Credit {
        item_id: String,
        name: String,
        /// Null where `MigrateLibraryDb` found none.
        person_type: Option<String>,
        role: Option<String>,
        sort_order: Option<i64>,
    }
    let stored = source_values::rows(
        source.connection(),
        "reading people",
        "SELECT m.ItemId, p.Name, p.PersonType, m.Role, m.SortOrder
         FROM PeopleBaseItemMap m JOIN Peoples p ON p.Id = m.PeopleId
         ORDER BY m.ItemId, m.ListOrder",
        |row| {
            Ok(Credit {
                item_id: row.get("ItemId")?,
                name: row.get("Name")?,
                person_type: row.get("PersonType")?,
                role: row.get("Role")?,
                sort_order: row.get("SortOrder")?,
            })
        },
    )?;
    let mut person_items: HashMap<&str, &str> = HashMap::new();
    for item in stored_items {
        if item.type_name == "MediaBrowser.Controller.Entities.Person"
            && let Some(name) = item.name.as_deref()
        {
            person_items.insert(name, item.id.as_str());
        }
    }
    let mut people: HashMap<Uuid, Vec<ItemPerson>> = HashMap::new();
    for credit in stored {
        let item = source_values::guid(&credit.item_id)?;
        let id = match person_items.get(credit.name.as_str()) {
            Some(id) => ItemId::from_uuid(source_values::guid(id)?),
            None => foxden_core::person_id(&credit.name, data_dir, PathCase::Sensitive),
        };
        let kind: PersonKind = credit
            .person_type
            .as_deref()
            .and_then(|kind| kind.parse::<PersonKind>().ok())
            .unwrap_or(PersonKind::Unknown);
        people.entry(item).or_default().push(ItemPerson {
            id,
            name: credit.name,
            kind,
            // Jellyfin stores no role as an empty one.
            role: credit.role.filter(|role| !role.is_empty()),
            sort_order: credit
                .sort_order
                .and_then(|order| i32::try_from(order).ok()),
            image_url: None,
        });
    }
    Ok(people)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(number: u128) -> ItemId {
        ItemId::from_uuid(Uuid::from_u128(number))
    }

    fn item(number: u128, kind: ItemKind) -> Item {
        Item::new(id(number), kind, "item")
    }

    fn position(items: &[Item], number: u128) -> usize {
        items
            .iter()
            .position(|item| item.id == id(number))
            .expect("the item is kept")
    }

    /// An extra (an owner, no parent) and a loose episode (its virtual
    /// season as deep as itself) come after what they link to, though
    /// listed first.
    #[test]
    fn items_come_after_the_items_they_link_to() {
        let library = 1;
        let series = 2;
        let season = 3;
        let episode = 4;
        let movie = 5;
        let trailer = 6;
        let mut extra = item(trailer, ItemKind::Trailer);
        extra.links.owner_id = Some(id(movie));
        extra.links.top_parent_id = Some(id(library));
        let mut loose = item(episode, ItemKind::Episode);
        loose.links.parent_id = Some(id(series));
        loose.links.series_id = Some(id(series));
        loose.links.season_id = Some(id(season));
        let mut virtual_season = item(season, ItemKind::Season);
        virtual_season.links.parent_id = Some(id(series));
        virtual_season.links.series_id = Some(id(series));
        let mut show = item(series, ItemKind::Series);
        show.links.parent_id = Some(id(library));
        let mut film = item(movie, ItemKind::Movie);
        film.links.parent_id = Some(id(library));
        let mut folder = item(library, ItemKind::CollectionFolder);
        folder.links.top_parent_id = Some(folder.id);
        let ordered = in_link_order(vec![extra, loose, virtual_season, show, film, folder]);
        let at = |number| position(&ordered, number);
        assert!(at(library) < at(movie), "the library first");
        assert!(at(movie) < at(trailer), "the owner first");
        assert!(at(library) < at(series), "the library first");
        assert!(at(series) < at(season), "the series first");
        assert!(at(season) < at(episode), "the season first");
    }

    /// Items linking in a circle (which Jellyfin does not store) are all
    /// kept.
    #[test]
    fn a_cycle_keeps_every_item() {
        let mut first = item(1, ItemKind::Folder);
        let mut second = item(2, ItemKind::Folder);
        first.links.parent_id = Some(second.id);
        second.links.parent_id = Some(first.id);
        let ordered = in_link_order(vec![first, second]);
        assert_eq!(ordered.len(), 2, "both kept");
    }
}
