//! What a user may do with an item: play it (`GetPlayAccess`), delete it
//! (`CanDelete`) and download it (`CanDownload`).

use foxden_core::Item;
use foxden_core::ItemKind;
use foxden_core::PermissionKind;
use foxden_db::UserDetails;
use foxden_model::generated::enums::PlayAccess;

/// Full with media playback allowed, else none.
#[must_use]
pub fn play_access(user: &UserDetails) -> PlayAccess {
    if user.has_permission(PermissionKind::EnableMediaPlayback) {
        PlayAccess::Full
    } else {
        PlayAccess::None
    }
}

/// `BaseItem.CanDelete(user)`, narrowed: the server never deletes media
/// (ADR 0070), whatever the process lock says, so only collections and
/// playlists, kept in the server's data folder, can be deleted. A
/// collection by an administrator or a user with collection management
/// (`BoxSet.IsAuthorizedToDelete`); a playlist by an administrator here
/// (its owner too, which callers that know the owner check:
/// `Playlist.CanDelete`). Without a user (an API key), whether the item
/// can be deleted at all.
#[must_use]
pub fn can_delete(item: &Item, user: Option<&UserDetails>) -> bool {
    if !item_can_be_deleted(item) {
        return false;
    }
    let Some(user) = user else {
        return true;
    };
    if user.has_permission(PermissionKind::IsAdministrator) {
        return true;
    }
    item.kind == ItemKind::BoxSet && user.has_permission(PermissionKind::EnableCollectionManagement)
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

/// `CanDelete()`, narrowed: a collection or a playlist with a path on
/// disk. Media, libraries, views and by-name items never.
fn item_can_be_deleted(item: &Item) -> bool {
    matches!(item.kind, ItemKind::BoxSet | ItemKind::Playlist) && is_file(item)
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
    use foxden_os::process_lock;

    use super::*;

    fn item(kind: ItemKind, path: Option<&str>) -> Item {
        let id = ItemId::from_key(kind, "/x", "/c", PathCase::Sensitive).expect("has a type");
        let mut item = Item::new(id, kind, "x");
        item.path = path.map(str::to_owned);
        item
    }

    #[test]
    fn media_are_never_deletable() {
        // Tests never run under the process lock: the rule holds without it.
        assert!(!process_lock::is_active(), "the lock is off in tests");
        let library = item(ItemKind::CollectionFolder, Some("/root/Movies"));
        let mut movie = item(ItemKind::Movie, Some("/m/Heat.mkv"));
        movie.links.top_parent_id = Some(library.id);
        let mut user = test_user();
        user.permissions.push(PermissionKind::IsAdministrator);
        user.permissions.push(PermissionKind::EnableContentDeletion);
        user.preferences.insert(
            "EnableContentDeletionFromFolders".to_owned(),
            vec![library.id.to_string()],
        );
        let mut folder_artist = item(ItemKind::MusicArtist, Some("/music/Can"));
        folder_artist.links.parent_id = Some(library.id);
        for media in [
            &movie,
            &library,
            &folder_artist,
            &item(ItemKind::Episode, Some("/tv/Show/S01E01.mkv")),
            &item(ItemKind::Series, Some("/tv/Show")),
            &item(ItemKind::Audio, Some("/music/Can/01.flac")),
        ] {
            assert!(!can_delete(media, None), "{:?} by an API key", media.kind);
            assert!(
                !can_delete(media, Some(&user)),
                "{:?} by an administrator allowed to delete content",
                media.kind
            );
        }
    }

    #[test]
    fn collections_need_collection_management() {
        let collection = item(
            ItemKind::BoxSet,
            Some("/data/data/collections/Crime [boxset]"),
        );
        assert!(can_delete(&collection, None), "an API key");
        assert!(
            !can_delete(&item(ItemKind::BoxSet, None), None),
            "not on disk"
        );
        let mut user = test_user();
        user.permissions.push(PermissionKind::EnableContentDeletion);
        assert!(
            !can_delete(&collection, Some(&user)),
            "content deletion is not enough"
        );
        user.permissions.clear();
        user.permissions
            .push(PermissionKind::EnableCollectionManagement);
        assert!(
            can_delete(&collection, Some(&user)),
            "collection management"
        );
        user.permissions.clear();
        user.permissions.push(PermissionKind::IsAdministrator);
        assert!(can_delete(&collection, Some(&user)), "an administrator");
        let playlist = item(ItemKind::Playlist, Some("/data/data/playlists/Mix"));
        assert!(can_delete(&playlist, None), "an API key");
        assert!(can_delete(&playlist, Some(&user)), "an administrator");
        user.permissions.clear();
        user.permissions
            .push(PermissionKind::EnableCollectionManagement);
        assert!(
            !can_delete(&playlist, Some(&user)),
            "a playlist is its owner's (checked by the callers)"
        );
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
