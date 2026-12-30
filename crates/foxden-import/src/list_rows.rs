//! `ListRows`: the members of playlists and collections as
//! `linked_children` rows, and playlists' owner, open access and shares
//! as `playlist_access` and `playlist_shares`.
//!
//! Jellyfin 10.11 keeps the members in each list's `Data` (its
//! `LinkedChildren`, by item id or path); its development line moved them
//! into a `LinkedChildren` table (`AddLinkedChildrenTable`,
//! `MigrateLinkedChildren`) and then out of `Data`
//! (`StripEmbeddedLinkedChildren`). Where the table exists it is the
//! record.

use std::collections::HashMap;
use std::collections::HashSet;

use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_db::CopyRows;
use foxden_db::CopyValue;
use serde_json::Value;
use uuid::Uuid;

use crate::import_error::ImportError;
use crate::item_ids::ItemIds;
use crate::jellyfin_source::JellyfinSource;
use crate::path_map::PathMap;
use crate::source_values;

/// The list rows, and the members that matched no imported item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ListRows {
    pub linked_children: CopyRows,
    pub playlist_access: CopyRows,
    pub playlist_shares: CopyRows,
    pub notes: Vec<String>,
}

/// An item with members, as stored.
struct SourceList {
    id: String,
    data: String,
}

/// A row of the development line's `LinkedChildren` table.
struct SourceLink {
    parent_id: String,
    child_id: String,
}

impl ListRows {
    /// The members and access of the playlists and collections among
    /// `items` (`ids` gives their ids from Jellyfin's); member paths are
    /// mapped through `target` to find them.
    ///
    /// # Errors
    /// A query fails or a value is not as Jellyfin stores it.
    pub(crate) fn read(
        source: &JellyfinSource,
        target: &PathMap,
        items: &[Item],
        ids: &ItemIds,
    ) -> Result<Self, ImportError> {
        let lists: HashMap<ItemId, ItemKind> = items
            .iter()
            .filter(|item| matches!(item.kind, ItemKind::Playlist | ItemKind::BoxSet))
            .map(|item| (item.id, item.kind))
            .collect();
        let by_path: HashMap<&str, ItemId> = items
            .iter()
            .filter_map(|item| Some((item.path.as_deref()?, item.id)))
            .collect();
        let users = source_values::user_ids(source.connection())?;
        let stored = source_values::rows(
            source.connection(),
            "reading playlists and collections",
            "SELECT Id, Data FROM BaseItems
             WHERE Data IS NOT NULL
               AND Type IN ('MediaBrowser.Controller.Playlists.Playlist',
                            'MediaBrowser.Controller.Entities.Movies.BoxSet')",
            |row| {
                Ok(SourceList {
                    id: row.get("Id")?,
                    data: row.get("Data")?,
                })
            },
        )?;
        let table_members = table_members(source)?;
        let mut rows = Self {
            linked_children: CopyRows::new(
                "linked_children",
                &["parent_id", "position", "child_id"],
            ),
            playlist_access: CopyRows::new(
                "playlist_access",
                &["playlist_id", "owner_user_id", "open_access"],
            ),
            playlist_shares: CopyRows::new(
                "playlist_shares",
                &["playlist_id", "user_id", "position", "can_edit"],
            ),
            notes: Vec::new(),
        };
        let members = Members {
            target,
            ids,
            by_path: &by_path,
        };
        for list in stored {
            let Some(id) = ids.get_stored(&list.id)? else {
                continue;
            };
            let Some(kind) = lists.get(&id) else {
                continue;
            };
            let data: Value = serde_json::from_str(&list.data).map_err(|error| {
                ImportError::Unsupported(format!("item {}'s Data is not JSON: {error}", list.id))
            })?;
            let resolved = members.of_list(&list.id, &data, table_members.as_ref());
            rows.push_members(id, &resolved);
            if *kind == ItemKind::Playlist {
                rows.push_access(id, &data, &users)?;
            }
        }
        Ok(rows)
    }

    /// The list's members in order, each once (`None`: a member that
    /// matched no imported item).
    fn push_members(&mut self, list: ItemId, resolved: &[Option<ItemId>]) {
        let mut seen = HashSet::new();
        let mut missing = 0;
        for member in resolved {
            let Some(member) = *member else {
                missing += 1;
                continue;
            };
            if !seen.insert(member) {
                continue;
            }
            let position = i64::try_from(seen.len() - 1).unwrap_or(i64::MAX);
            self.linked_children.push(&[
                CopyValue::Uuid(list.as_uuid()),
                CopyValue::Integer(position),
                CopyValue::Uuid(member.as_uuid()),
            ]);
        }
        if missing > 0 {
            self.notes.push(format!(
                "{missing} members of {list} match no imported item and are left out"
            ));
        }
    }

    /// The playlist's owner, open access and shares (users that exist,
    /// each once: Jellyfin keeps the list a client sent, repeats
    /// included; the first is kept, as the playlist routes here keep it,
    /// and a second would break `playlist_shares`' key and the import).
    fn push_access(
        &mut self,
        playlist: ItemId,
        data: &Value,
        users: &HashSet<Uuid>,
    ) -> Result<(), ImportError> {
        let Some(owner) = data.get("OwnerUserId").and_then(Value::as_str) else {
            return Ok(());
        };
        let open = data
            .get("OpenAccess")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let owner = source_values::guid(owner)?;
        if !users.contains(&owner) {
            self.notes.push(format!(
                "playlist {playlist}'s owner is no longer a user; it is left without access rules"
            ));
            return Ok(());
        }
        self.playlist_access.push(&[
            CopyValue::Uuid(playlist.as_uuid()),
            CopyValue::Uuid(owner),
            CopyValue::Bool(open),
        ]);
        let shares = data
            .get("Shares")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let mut position = 0;
        let mut shared = HashSet::new();
        for share in shares {
            let Some(user) = share.get("UserId").and_then(Value::as_str) else {
                continue;
            };
            let user = source_values::guid(user)?;
            if !users.contains(&user) || !shared.insert(user) {
                continue;
            }
            let can_edit = share
                .get("CanEdit")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            self.playlist_shares.push(&[
                CopyValue::Uuid(playlist.as_uuid()),
                CopyValue::Uuid(user),
                CopyValue::Integer(position),
                CopyValue::Bool(can_edit),
            ]);
            position += 1;
        }
        Ok(())
    }
}

/// How members are found among the imported items.
struct Members<'a> {
    target: &'a PathMap,
    ids: &'a ItemIds,
    /// Imported items by their path here.
    by_path: &'a HashMap<&'a str, ItemId>,
}

impl Members<'_> {
    /// The members of the list Jellyfin calls `list_id`, in order: from
    /// `table` (the `LinkedChildren` table, when the database has one),
    /// else from its `data` (`None`: a member matching no imported item).
    fn of_list(
        &self,
        list_id: &str,
        data: &Value,
        table: Option<&HashMap<String, Vec<String>>>,
    ) -> Vec<Option<ItemId>> {
        let mut resolved = Vec::new();
        if let Some(table) = table {
            for child in table.get(&list_id.to_uppercase()).into_iter().flatten() {
                resolved.push(self.by_id(child));
            }
            return resolved;
        }
        let children = data
            .get("LinkedChildren")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default();
        for child in children {
            resolved.push(self.resolve(child));
        }
        resolved
    }

    /// The imported item Jellyfin calls `id`.
    fn by_id(&self, id: &str) -> Option<ItemId> {
        let id = Uuid::parse_str(id).ok()?;
        self.ids.get(ItemId::from_uuid(id))
    }

    /// A `LinkedChildren` entry's item: by its `ItemId` when that item is
    /// imported, else by its path.
    fn resolve(&self, child: &Value) -> Option<ItemId> {
        let by_id = child
            .get("ItemId")
            .and_then(Value::as_str)
            .and_then(|id| self.by_id(id));
        by_id.or_else(|| {
            let path = child.get("Path").and_then(Value::as_str)?;
            let mapped = self.target.map(path);
            self.by_path.get(mapped.to_string_lossy().as_ref()).copied()
        })
    }
}

/// The members in the `LinkedChildren` table by list id (uppercase, as
/// stored), in order; `None` when the database has no such table.
///
/// # Errors
/// A query fails.
fn table_members(
    source: &JellyfinSource,
) -> Result<Option<HashMap<String, Vec<String>>>, ImportError> {
    let context = "reading the members of playlists and collections";
    let tables = source_values::rows(
        source.connection(),
        context,
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'LinkedChildren'",
        |row| row.get::<_, String>("name"),
    )?;
    if tables.is_empty() {
        return Ok(None);
    }
    let links = source_values::rows(
        source.connection(),
        context,
        // `LinkedChildType` 0 and 1 (`Manual`, `Shortcut`) are members;
        // 2 and 3 link alternate versions, which a scan finds here.
        "SELECT ParentId, ChildId FROM LinkedChildren
         WHERE ChildType IN (0, 1)
         ORDER BY ParentId, SortOrder, rowid",
        |row| {
            Ok(SourceLink {
                parent_id: row.get("ParentId")?,
                child_id: row.get("ChildId")?,
            })
        },
    )?;
    let mut members: HashMap<String, Vec<String>> = HashMap::new();
    for link in links {
        members
            .entry(link.parent_id.to_uppercase())
            .or_default()
            .push(link.child_id);
    }
    Ok(Some(members))
}
