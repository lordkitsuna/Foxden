//! Items for a music library: artist folders, album folders and tracks.

use std::collections::HashMap;
use std::path::Path;
use std::path::PathBuf;

use foxden_core::AudioData;
use foxden_core::ItemKind;
use foxden_core::MediaType;
use foxden_naming::extensions;

use crate::build::BuildContext;
use crate::build::ScannedItem;
use crate::build::artwork;
use crate::build::series_items;
use crate::metadata::ImageOwnerKind;
use crate::resolve::ResolvedMusic;
use crate::walk::FolderTree;

/// `MusicArtist` and `MusicAlbum` folder items and `Audio` tracks; each a
/// child of its album, else its artist, else `library`. Tracks take their
/// album and album artist from the folders until tags are read.
#[must_use]
pub fn music_items(
    context: &BuildContext<'_>,
    tree: &FolderTree,
    music: &ResolvedMusic,
    library: &ScannedItem,
) -> Vec<ScannedItem> {
    let mut items = Vec::new();
    let mut artists: HashMap<&PathBuf, usize> = HashMap::new();
    for artist in &music.artists {
        let mut item = context.new_item(
            ItemKind::MusicArtist,
            tree.entry(&artist.path),
            &artist.path,
            &artist.name,
        );
        item.links.parent_id = Some(library.item.id);
        let owner = series_items::folder_owner(ImageOwnerKind::MusicArtist, &artist.path);
        item.images = artwork::artwork(tree, &owner, &artist.path);
        artists.insert(&artist.path, items.len());
        let mut scanned = ScannedItem::new(item, library.child_ancestors());
        scanned.nfo.clone_from(&artist.nfo);
        items.push(scanned);
    }
    let mut albums: HashMap<&PathBuf, usize> = HashMap::new();
    for album in &music.albums {
        let parent = album
            .artist
            .as_ref()
            .and_then(|artist| artists.get(artist))
            .map_or(library, |&index| &items[index]);
        let artist_name =
            (parent.item.kind == ItemKind::MusicArtist).then(|| parent.item.names.name.clone());
        let mut item = context.new_item(
            ItemKind::MusicAlbum,
            tree.entry(&album.path),
            &album.path,
            &album.name,
        );
        item.links.parent_id = Some(parent.item.id);
        item.dates.production_year = album.production_year;
        let owner = series_items::folder_owner(ImageOwnerKind::MusicAlbum, &album.path);
        item.images = artwork::artwork(tree, &owner, &album.path);
        let mut scanned = ScannedItem::new(item, parent.child_ancestors());
        scanned.item.values.album_artists.extend(artist_name);
        scanned.nfo.clone_from(&album.nfo);
        albums.insert(&album.path, items.len());
        items.push(scanned);
    }
    for track in &music.tracks {
        let parent = track
            .album
            .as_ref()
            .and_then(|album| albums.get(album))
            .or_else(|| track.artist.as_ref().and_then(|artist| artists.get(artist)))
            .map_or(library, |&index| &items[index]);
        let scanned = track_item(context, tree, &track.path, parent);
        items.push(scanned);
    }
    items
}

/// A track, child of `parent` (its album, artist or the library).
fn track_item(
    context: &BuildContext<'_>,
    tree: &FolderTree,
    path: &Path,
    parent: &ScannedItem,
) -> ScannedItem {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut item = context.new_item(
        ItemKind::Audio,
        tree.entry(path),
        path,
        extensions::stem(&name),
    );
    item.media_type = Some(MediaType::Audio);
    item.links.parent_id = Some(parent.item.id);
    let is_album = parent.item.kind == ItemKind::MusicAlbum;
    item.audio = Some(AudioData {
        album: is_album.then(|| parent.item.names.name.clone()),
        ..AudioData::default()
    });
    item.file = Some(tree.file_data(path));
    let mut scanned = ScannedItem::new(item, parent.child_ancestors());
    scanned
        .item
        .values
        .album_artists
        .clone_from(&parent.item.values.album_artists);
    if parent.item.kind == ItemKind::MusicArtist {
        scanned
            .item
            .values
            .album_artists
            .push(parent.item.names.name.clone());
    }
    scanned
}
