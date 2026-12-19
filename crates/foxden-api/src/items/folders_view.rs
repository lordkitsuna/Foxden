//! The Folders view (`EnableFolderView`): one view for every user, named
//! "Folders" in the server's language (`LibraryManager.GetNamedView(name,
//! folders, "")`), whose children are the libraries the user may see
//! (`UserViewBuilder`: the user root folder's children). Jellyfin stores
//! it; here it is made on request and, as a parent, stands for the user
//! root folder (`item_list::parent`).

use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;

use crate::ApiError;
use crate::AppState;
use crate::items::collection_routes;
use crate::items::item_list;
use crate::items::playlist_routes;

/// The view's path, `<metadata>/views/folders`.
fn path(state: &AppState) -> String {
    state
        .environment
        .paths
        .metadata_dir()
        .join("views")
        .join("folders")
        .to_string_lossy()
        .into_owned()
}

/// The view's name: "Folders" in the server's language.
fn name(state: &AppState) -> String {
    let culture = state.config.server().ui_culture.clone();
    foxden_core::localization::localized_string("Folders", &culture)
}

/// `GetNewItemId(path + "_namedview_" + name, typeof(UserView))`.
#[must_use]
pub fn view_id(state: &AppState) -> ItemId {
    let key = format!("{}_namedview_{}", path(state), name(state));
    let program_data = state.environment.paths.data_dir.to_string_lossy();
    let case = collection_routes::path_case(state);
    ItemId::from_key(ItemKind::UserView, &key, &program_data, case)
        .expect("UserView has a .NET type")
}

/// The view, when the server shows it and has a user root folder (whose
/// dates it takes, being made anew each time).
///
/// # Errors
/// A query fails.
pub async fn view(state: &AppState) -> Result<Option<Item>, ApiError> {
    if !state.config.server().enable_folder_view {
        return Ok(None);
    }
    let Some(root) = item_list::root(state, ItemKind::UserRootFolder).await? else {
        return Ok(None);
    };
    let mut view = playlist_routes::folder_item(
        state,
        view_id(state),
        ItemKind::UserView,
        &path(state),
        &name(state),
    );
    view.dates = root.dates;
    Ok(Some(view))
}

/// Whether `id` is the Folders view the server shows.
#[must_use]
pub fn is_view(state: &AppState, id: ItemId) -> bool {
    state.config.server().enable_folder_view && view_id(state) == id
}
