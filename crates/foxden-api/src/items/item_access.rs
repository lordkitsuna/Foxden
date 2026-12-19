//! What a user may do with an item: play it (`GetPlayAccess`), delete it
//! (`CanDelete`) and download it (`CanDownload`).

use foxden_core::Item;
use foxden_core::ItemKind;
use foxden_core::PermissionKind;
use foxden_db::UserDetails;
use foxden_model::JfGuid;
use foxden_model::generated::enums::PlayAccess;
use foxden_os::process_lock;

/// Full with media playback allowed, else none.
#[must_use]
pub fn play_access(user: &UserDetails) -> PlayAccess {
    if user.has_permission(PermissionKind::EnableMediaPlayback) {
        PlayAccess::Full
    } else {
        PlayAccess::None
    }
}

/// `BaseItem.CanDelete(user)`: the item can be deleted and the user may
/// delete everywhere or in the item's library
/// (`EnableContentDeletionFromFolders`). Without a user (an API key),
/// only whether the item can be deleted. While the server is locked
/// (`foxden_os::process_lock`, Phase 29) the media are read-only: only
/// collections and playlists, kept in the server's data folder, can be.
#[must_use]
pub fn can_delete(item: &Item, user: Option<&UserDetails>) -> bool {
    if !item_can_be_deleted(item) {
        return false;
    }
    if process_lock::is_active() && !matches!(item.kind, ItemKind::BoxSet | ItemKind::Playlist) {
        return false;
    }
    let Some(user) = user else {
        return true;
    };
    if user.has_permission(PermissionKind::EnableContentDeletion) {
        return true;
    }
    let Some(library) = item.links.top_parent_id else {
        return false;
    };
    let allowed = user.preference("EnableContentDeletionFromFolders");
    allowed
        .iter()
        .filter_map(|id| id.parse::<JfGuid>().ok())
        .any(|id| id.into_uuid() == library.as_uuid())
}

/// `BaseItem.CanDownload(user)`: a file the user may download.
#[must_use]
pub fn can_download(item: &Item, user: Option<&UserDetails>) -> bool {
    let downloadable = matches!(
        item.kind,
        ItemKind::Video
            | ItemKind::Movie
            | ItemKind::Episode
            | ItemKind::MusicVideo
            | ItemKind::Trailer
            | ItemKind::Audio
            | ItemKind::AudioBook
            | ItemKind::Book
            | ItemKind::Photo
    ) && is_file(item);
    downloadable
        && user.is_none_or(|user| user.has_permission(PermissionKind::EnableContentDownloading))
}

/// `CanDelete()`: a file or folder on disk, never a root, library, view
/// or by-name item.
fn item_can_be_deleted(item: &Item) -> bool {
    let never = matches!(
        item.kind,
        ItemKind::AggregateFolder
            | ItemKind::CollectionFolder
            | ItemKind::UserView
            | ItemKind::BasePluginFolder
            | ItemKind::ManualPlaylistsFolder
            | ItemKind::PlaylistsFolder
            | ItemKind::Person
            | ItemKind::Genre
            | ItemKind::MusicGenre
            | ItemKind::Studio
            | ItemKind::Year
    );
    // An artist without a parent is one accessed by name.
    let by_name_artist = item.kind == ItemKind::MusicArtist && item.links.parent_id.is_none();
    !never && !by_name_artist && is_file(item)
}

/// `IsFileProtocol`: a path on disk.
fn is_file(item: &Item) -> bool {
    match item.path.as_deref() {
        None | Some("") => false,
        Some(path) => !path.contains("://") || path.starts_with("file://"),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use foxden_core::ItemId;
    use foxden_core::PathCase;

    use super::*;

    fn item(kind: ItemKind, path: Option<&str>) -> Item {
        let id = ItemId::from_key(kind, "/x", "/c", PathCase::Sensitive).expect("has a type");
        let mut item = Item::new(id, kind, "x");
        item.path = path.map(str::to_owned);
        item
    }

    #[test]
    fn deleting_needs_a_file_and_a_permission() {
        let library = item(ItemKind::CollectionFolder, Some("/root/Movies"));
        let mut movie = item(ItemKind::Movie, Some("/m/Heat.mkv"));
        movie.links.top_parent_id = Some(library.id);
        assert!(can_delete(&movie, None), "an API key");
        assert!(!can_delete(&library, None), "libraries never");
        assert!(
            !can_delete(&item(ItemKind::Movie, Some("http://x/y")), None),
            "not a file"
        );
        assert!(!can_delete(&item(ItemKind::Movie, None), None), "no path");
        assert!(
            !can_delete(&item(ItemKind::MusicArtist, Some("/meta/a")), None),
            "an artist by name"
        );
        let mut folder_artist = item(ItemKind::MusicArtist, Some("/music/Can"));
        folder_artist.links.parent_id = Some(library.id);
        assert!(can_delete(&folder_artist, None), "an artist folder");
        let mut user = test_user();
        assert!(!can_delete(&movie, Some(&user)), "no permission");
        user.preferences.insert(
            "EnableContentDeletionFromFolders".to_owned(),
            vec![library.id.to_string()],
        );
        assert!(can_delete(&movie, Some(&user)), "allowed in its library");
        user.preferences.clear();
        user.permissions.push(PermissionKind::EnableContentDeletion);
        assert!(can_delete(&movie, Some(&user)), "allowed everywhere");
    }

    #[test]
    fn downloading_needs_a_media_file_and_a_permission() {
        let movie = item(ItemKind::Movie, Some("/m/Heat.mkv"));
        let mut user = test_user();
        assert!(can_download(&movie, None), "an API key");
        assert!(!can_download(&movie, Some(&user)), "no permission");
        user.permissions
            .push(PermissionKind::EnableContentDownloading);
        assert!(can_download(&movie, Some(&user)), "allowed");
        assert!(
            !can_download(&item(ItemKind::Series, Some("/tv/Show")), Some(&user)),
            "folders are not files"
        );
        assert_eq!(play_access(&user), PlayAccess::None);
        user.permissions.push(PermissionKind::EnableMediaPlayback);
        assert_eq!(play_access(&user), PlayAccess::Full);
    }

    fn test_user() -> UserDetails {
        UserDetails {
            permissions: Vec::new(),
            preferences: BTreeMap::new(),
            ..UserDetails::default()
        }
    }
}
