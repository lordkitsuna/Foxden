//! The per-user parts of a page of DTOs (`AttachUserSpecificInfo`,
//! `UserDataManager.GetUserDataDto`, `Folder.FillUserDataDtoValues`),
//! loaded with at most three queries per page: the user's data for the
//! page's keys, the visible items under each folder, and folders' direct
//! children.

use std::collections::HashMap;
use std::collections::HashSet;

use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::PermissionKind;
use foxden_core::UserItemData;
use foxden_core::UserRating;
use foxden_db::ContentRestrictions;
use foxden_db::FolderCount;
use foxden_db::ItemQuery;
use foxden_db::UserDetails;
use foxden_model::JfDateTime;
use foxden_model::JfGuid;
use foxden_model::generated::enums::ItemFields;
use foxden_model::generated::objects::BaseItemDto;
use foxden_model::generated::objects::UserItemDataDto;

use crate::ApiError;
use crate::AppState;
use crate::DtoOptions;
use crate::items::folders_view;
use crate::items::item_access;
use crate::items::item_list;
use crate::items::playlist_routes;

/// The Folders view of a page and the folder it counts the children of.
#[derive(Debug, Clone, Copy)]
struct FoldersView {
    view: ItemId,
    user_root: ItemId,
}

/// A user's data and counts for one page.
#[derive(Debug)]
pub struct UserDataBatch<'a> {
    user: &'a UserDetails,
    /// Stored data by user data key.
    data: HashMap<String, UserItemData>,
    /// Visible, non-virtual, non-folder items under each counted folder.
    descendants: HashMap<ItemId, FolderCount>,
    /// Visible direct children of each folder (`ChildCount`).
    children: HashMap<ItemId, i64>,
    /// The folder a user's playlists view counts the items of.
    playlists_folder: ItemId,
    /// The Folders view, which counts the user root folder's children
    /// (the libraries), and that folder, when the page has the view.
    folders_view: Option<FoldersView>,
    /// The playlists among the items the user owns (asked for with
    /// `CanDelete`).
    owned_playlists: HashSet<ItemId>,
}

impl<'a> UserDataBatch<'a> {
    /// Loads `user`'s data for `items` and the folder counts `options`
    /// ask for.
    ///
    /// # Errors
    /// A query fails.
    pub async fn load(
        state: &AppState,
        user: &'a UserDetails,
        items: &[Item],
        options: &DtoOptions,
    ) -> Result<Self, ApiError> {
        let mut batch = Self {
            user,
            data: HashMap::new(),
            descendants: HashMap::new(),
            children: HashMap::new(),
            playlists_folder: playlist_routes::playlists_folder_id(state),
            folders_view: None,
            owned_playlists: HashSet::new(),
        };
        let folders = folders_view::view_id(state);
        if items.iter().any(|item| item.id == folders)
            && let Some(user_root) = item_list::root_id(state, ItemKind::UserRootFolder).await?
        {
            batch.folders_view = Some(FoldersView {
                view: folders,
                user_root,
            });
        }
        if options.contains_field(ItemFields::CanDelete) {
            let playlists: Vec<ItemId> = items
                .iter()
                .filter(|item| item.kind == ItemKind::Playlist)
                .map(|item| item.id)
                .collect();
            if !playlists.is_empty() {
                let access = state.database.playlist_access();
                let owned = access.owned_by(user.id, &playlists).await?;
                batch.owned_playlists.extend(owned);
            }
        }
        let wants_children = options.contains_field(ItemFields::ChildCount);
        // A playlist shows its item count whatever the options ask
        // (`AttachUserSpecificInfo`: `LinkedChildren.Length`).
        let has_playlists = items.iter().any(|item| item.kind == ItemKind::Playlist);
        if !options.enable_user_data && !wants_children && !has_playlists {
            return Ok(batch);
        }
        if options.enable_user_data {
            let keys: Vec<String> = items
                .iter()
                .map(|item| item.user_data_key.clone())
                .collect();
            for data in state.database.user_data().get_many(user.id, &keys).await? {
                batch.data.insert(data.key.clone(), data);
            }
        }
        batch.load_descendant_counts(state, items).await?;
        if wants_children {
            batch.load_child_counts(state, items).await?;
        }
        Ok(batch)
    }

    /// The linked and descendant item counts of the folders that count
    /// their items.
    async fn load_descendant_counts(
        &mut self,
        state: &AppState,
        items: &[Item],
    ) -> Result<(), ApiError> {
        let repository = state.database.items();
        let linked: Vec<ItemId> = items
            .iter()
            .filter(|item| has_linked_children(item.kind))
            .map(|item| item.id)
            .collect();
        if !linked.is_empty() {
            let query = ItemQuery {
                is_virtual: Some(false),
                ..visible_to(self.user)
            };
            for count in repository.linked_counts(&query, &linked).await? {
                self.descendants.insert(count.folder, count);
            }
        }
        let counted: Vec<ItemId> = items
            .iter()
            .filter(|item| {
                item.is_folder && counts_descendants(item.kind) && !has_linked_children(item.kind)
            })
            .map(|item| self.counted_id(item))
            .collect();
        if !counted.is_empty() {
            let query = ItemQuery {
                is_folder: Some(false),
                is_virtual: Some(false),
                ..visible_to(self.user)
            };
            for count in repository.descendant_counts(&query, &counted).await? {
                self.descendants.insert(count.folder, count);
            }
        }
        Ok(())
    }

    /// The direct child counts of the folders that count children.
    async fn load_child_counts(
        &mut self,
        state: &AppState,
        items: &[Item],
    ) -> Result<(), ApiError> {
        let repository = state.database.items();
        let parents: Vec<ItemId> = items
            .iter()
            .filter(|item| {
                item.is_folder
                    && !child_count_is_recursive(item.kind)
                    && !has_linked_children(item.kind)
            })
            .map(|item| self.counted_id(item))
            .collect();
        if !parents.is_empty() {
            // A series counts its seasons, not episodes loose in its folder.
            let query = ItemQuery {
                is_virtual: Some(false),
                exclude_kinds: vec![ItemKind::Episode],
                ..visible_to(self.user)
            };
            for count in repository.child_counts(&query, &parents).await? {
                self.children.insert(count.folder, count.total);
            }
        }
        Ok(())
    }

    /// The folder whose items `item` counts (`UserView.GetChildCount`):
    /// the user root folder for the Folders view (its children are the
    /// libraries), the playlists folder for a playlists view, else the
    /// item itself.
    fn counted_id(&self, item: &Item) -> ItemId {
        if item.kind != ItemKind::UserView {
            return item.id;
        }
        match self.folders_view {
            Some(folders) if folders.view == item.id => folders.user_root,
            _ => self.playlists_folder,
        }
    }

    /// The user the batch is for.
    #[must_use]
    pub const fn user(&self) -> &'a UserDetails {
        self.user
    }

    /// The user's stored data loaded for the page, by user data key:
    /// every item's when the options enabled user data, else none.
    #[must_use]
    pub const fn stored(&self) -> &HashMap<String, UserItemData> {
        &self.data
    }

    /// `Playlist.CanDelete`: a playlist is deleted by its owner or an
    /// administrator only (the delete route's rule).
    #[must_use]
    pub fn may_delete_playlist(&self, playlist: ItemId) -> bool {
        self.user.has_permission(PermissionKind::IsAdministrator)
            || self.owned_playlists.contains(&playlist)
    }

    /// `AttachUserSpecificInfo`: user data, item counts, play access and
    /// the folder-only fields.
    pub fn add_fields(&self, dto: &mut BaseItemDto, item: &Item, options: &DtoOptions) {
        if options.enable_user_data {
            let with_recursive = options.contains_field(ItemFields::RecursiveItemCount);
            let (data, recursive) = self.user_data(item, with_recursive);
            dto.user_data = Some(data);
            dto.recursive_item_count = recursive;
        }
        if item.is_folder {
            self.add_folder_fields(dto, item, options);
        }
        if options.contains_field(ItemFields::PlayAccess) {
            dto.play_access = Some(item_access::play_access(self.user));
        }
    }

    /// The user data DTO of `item`, and its recursive item count when
    /// asked for and the folder counts its items.
    #[must_use]
    pub fn user_data(&self, item: &Item, with_recursive: bool) -> (UserItemDataDto, Option<i32>) {
        let blank;
        let data = match self.data.get(&item.user_data_key) {
            Some(data) => data,
            None => {
                blank = UserItemData::new(item.user_data_key.clone());
                &blank
            }
        };
        let mut dto = from_user_data(item, data);
        if !item.is_folder {
            dto.played_percentage = played_percentage(item, data);
            return (dto, None);
        }
        if !counts_descendants(item.kind) {
            return (dto, None);
        }
        let counts = self.descendants.get(&self.counted_id(item));
        let total = counts.map_or(0, |count| count.total);
        let recursive = with_recursive.then(|| to_i32(total));
        if has_played_status(item) {
            let unplayed = counts.map_or(0, |count| count.unplayed);
            dto.unplayed_item_count = Some(to_i32(unplayed));
            match recursive.filter(|count| *count > 0) {
                Some(count) => {
                    let percentage =
                        100.0 - (f64::from(to_i32(unplayed)) / f64::from(count)) * 100.0;
                    dto.played_percentage = Some(percentage);
                    dto.played = percentage >= 100.0;
                }
                None => dto.played = unplayed == 0,
            }
        }
        (dto, recursive)
    }

    /// Child counts, cumulative runtime and last media added.
    fn add_folder_fields(&self, dto: &mut BaseItemDto, item: &Item, options: &DtoOptions) {
        let linked_total = || {
            self.descendants
                .get(&item.id)
                .map_or(0, |count| count.total)
        };
        if child_count_is_recursive(item.kind) {
            dto.child_count = dto.recursive_item_count;
        }
        if item.kind == ItemKind::Playlist && dto.child_count.is_none() {
            // `LinkedChildren.Length` when not empty (here: those the
            // user may see).
            dto.child_count = Some(linked_total()).filter(|count| *count > 0).map(to_i32);
        }
        if options.contains_field(ItemFields::ChildCount) && dto.child_count.is_none() {
            let count = if child_count_is_recursive(item.kind) || has_linked_children(item.kind) {
                self.descendants
                    .get(&item.id)
                    .map_or(0, |count| count.total)
            } else {
                self.children
                    .get(&self.counted_id(item))
                    .copied()
                    .unwrap_or(0)
            };
            dto.child_count = Some(to_i32(count));
        }
        if options.contains_field(ItemFields::CumulativeRunTimeTicks) {
            dto.cumulative_run_time_ticks = item.run_time_ticks;
        }
        if options.contains_field(ItemFields::DateLastMediaAdded) {
            dto.date_last_media_added = item.dates.date_last_media_added.map(JfDateTime::from);
        }
    }
}

/// What `user` has stored for `item`, or a blank record under its key.
///
/// # Errors
/// The query fails.
pub async fn stored_user_data(
    state: &AppState,
    user: &UserDetails,
    item: &Item,
) -> Result<UserItemData, ApiError> {
    let stored = state
        .database
        .user_data()
        .get(user.id, &item.user_data_key)
        .await?;
    Ok(stored.unwrap_or_else(|| UserItemData::new(item.user_data_key.clone())))
}

/// A query for what `user` may see.
fn visible_to(user: &UserDetails) -> ItemQuery {
    ItemQuery {
        user_id: Some(user.id),
        restrictions: Some(ContentRestrictions::for_user(user)),
        ..ItemQuery::default()
    }
}

/// The stored values as sent (`GetUserItemDataDto`).
fn from_user_data(item: &Item, data: &UserItemData) -> UserItemDataDto {
    UserItemDataDto {
        is_favorite: data.is_favorite,
        item_id: JfGuid::from(item.id.as_uuid()),
        key: data.key.clone(),
        last_played_date: data.last_played_date.map(JfDateTime::from),
        likes: data.likes(),
        play_count: data.play_count,
        playback_position_ticks: data.playback_position_ticks,
        played: data.played,
        played_percentage: None,
        rating: data.rating.map(UserRating::value),
        unplayed_item_count: None,
    }
}

/// `BaseItem.FillUserDataDtoValues`: the resume position as a share of
/// the runtime, when both are known.
fn played_percentage(item: &Item, data: &UserItemData) -> Option<f64> {
    let runtime = item.run_time_ticks.filter(|ticks| *ticks > 0)?;
    #[expect(
        clippy::cast_precision_loss,
        reason = "Jellyfin divides the ticks as doubles"
    )]
    let share = data.playback_position_ticks as f64 / runtime as f64;
    (share > 0.0).then_some(100.0 * share)
}

fn to_i32(count: i64) -> i32 {
    i32::try_from(count).unwrap_or(i32::MAX)
}

/// Folders whose user data comes from their items
/// (`SupportsUserDataFromChildren`): not libraries, views and roots ("too
/// slow" in Jellyfin) or artists accessed by name. Collections and
/// playlists count their linked items.
const fn counts_descendants(kind: ItemKind) -> bool {
    matches!(
        kind,
        ItemKind::Folder
            | ItemKind::Series
            | ItemKind::Season
            | ItemKind::MusicAlbum
            | ItemKind::MusicArtist
            | ItemKind::PhotoAlbum
            | ItemKind::Playlist
            | ItemKind::BoxSet
    )
}

/// Folders whose items are linked, not below them (ADR 0016).
const fn has_linked_children(kind: ItemKind) -> bool {
    matches!(kind, ItemKind::Playlist | ItemKind::BoxSet)
}

/// Folders with a played state (`SupportsPlayedStatus`): playlists only
/// of videos.
fn has_played_status(item: &Item) -> bool {
    match item.kind {
        ItemKind::Folder | ItemKind::Series | ItemKind::Season | ItemKind::BoxSet => true,
        ItemKind::Playlist => item.media_type == Some(foxden_core::MediaType::Video),
        _ => false,
    }
}

/// Folders whose child count is their recursive item count (`DtoService`
/// assumes so for albums, seasons and playlists).
const fn child_count_is_recursive(kind: ItemKind) -> bool {
    matches!(
        kind,
        ItemKind::MusicAlbum | ItemKind::Season | ItemKind::Playlist
    )
}

#[cfg(test)]
mod tests {
    use foxden_core::PathCase;

    use super::*;

    #[test]
    fn played_percentage_needs_a_runtime_and_a_position() {
        let id = ItemId::from_key(ItemKind::Movie, "/m/Heat.mkv", "/c", PathCase::Sensitive)
            .expect("movie");
        let mut movie = Item::new(id, ItemKind::Movie, "Heat");
        let mut data = UserItemData::new("key".to_owned());
        data.playback_position_ticks = 250;
        assert_eq!(played_percentage(&movie, &data), None, "no runtime");
        movie.run_time_ticks = Some(0);
        assert_eq!(played_percentage(&movie, &data), None, "zero runtime");
        movie.run_time_ticks = Some(1000);
        assert_eq!(played_percentage(&movie, &data), Some(25.0));
        data.playback_position_ticks = 0;
        assert_eq!(played_percentage(&movie, &data), None, "not started");
    }

    #[test]
    fn the_dto_carries_the_stored_values() {
        let id = ItemId::from_key(ItemKind::Movie, "/m/Heat.mkv", "/c", PathCase::Sensitive)
            .expect("movie");
        let movie = Item::new(id, ItemKind::Movie, "Heat");
        let mut data = UserItemData::new("tt0113277".to_owned());
        data.set_likes(Some(true));
        data.play_count = 3;
        let json = serde_json::to_value(from_user_data(&movie, &data)).expect("json");
        assert_eq!(json["Key"], "tt0113277");
        assert_eq!(json["Rating"], 10.0);
        assert_eq!(json["Likes"], true);
        assert_eq!(json["PlayCount"], 3);
        assert_eq!(json["ItemId"], id.as_uuid().simple().to_string());
        assert!(json.get("LastPlayedDate").is_none(), "never played");
        assert!(json.get("PlayedPercentage").is_none(), "not computed here");
    }
}
