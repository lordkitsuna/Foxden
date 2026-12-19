//! The playlists view: Jellyfin shows the playlists folder to each user
//! through a `UserView` of their own (`UserView.IsUserSpecific`,
//! `LibraryManager.GetNamedView`), whose id clients keep (home sections).
//! It is made on request here, never stored, so only routes that read an
//! item resolve it (`item_list::visible_item_or_view`, `item_list::parent`).

use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use uuid::Uuid;

use crate::ApiError;
use crate::AppState;
use crate::items::collection_routes;
use crate::items::item_list;
use crate::items::playlist_routes;

/// `GetNamedView(user, name, parentId, viewType, sortName)`'s id for the
/// playlists view of `user` over `folder`: the hash of
/// `38_namedview_` + name + user id + folder id + view type.
#[must_use]
pub fn view_id(state: &AppState, user: Uuid, folder: &Item) -> ItemId {
    let key = format!(
        "38_namedview_{}{}{}playlists",
        folder.names.name,
        user.simple(),
        folder.id.as_uuid().simple()
    );
    let case = collection_routes::path_case(state);
    ItemId::from_key(ItemKind::UserView, &key, "", case).expect("UserView has a .NET type")
}

/// The playlists view of `user` over `folder`: named and sorted as the
/// folder, under no parent, with its path where Jellyfin keeps it
/// (`<metadata>/views/<id>`).
#[must_use]
pub fn view(state: &AppState, user: Uuid, folder: &Item) -> Item {
    let id = view_id(state, user, folder);
    let mut view = Item::new(id, ItemKind::UserView, &folder.names.name);
    view.names.sort_name.clone_from(&folder.names.sort_name);
    view.is_folder = true;
    view.dates = folder.dates.clone();
    let path = state
        .environment
        .paths
        .metadata_dir()
        .join("views")
        .join(id.as_uuid().simple().to_string());
    view.path = Some(path.to_string_lossy().into_owned());
    view
}

/// The playlists folder, when `id` is `user`'s playlists view.
///
/// # Errors
/// A query fails.
pub async fn folder_of(state: &AppState, user: Uuid, id: ItemId) -> Result<Option<Item>, ApiError> {
    let folder_id = playlist_routes::playlists_folder_id(state);
    let Some(folder) = item_list::item(state, folder_id).await? else {
        return Ok(None);
    };
    Ok((view_id(state, user, &folder) == id).then_some(folder))
}
