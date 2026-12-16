//! `resolve_music` on Lidarr-style folders.

use std::fs;
use std::path::Path;
use std::path::PathBuf;

use foxden_library::resolve;
use foxden_library::resolve::ResolvedMusic;
use foxden_library::walk::WalkOptions;
use foxden_library::walk::walk;
use tempfile::TempDir;

async fn music(files: &[&str]) -> (TempDir, PathBuf, ResolvedMusic) {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().join("music");
    fs::create_dir_all(&root).expect("root");
    for relative in files {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        fs::write(&path, "x").expect("file");
    }
    let tree = walk(&root, WalkOptions::default()).await.expect("walk");
    let found = resolve::resolve_music(&tree);
    (dir, root, found)
}

fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .expect("below the root")
        .to_string_lossy()
        .into_owned()
}

fn artists(root: &Path, music: &ResolvedMusic) -> Vec<String> {
    music
        .artists
        .iter()
        .map(|artist| relative(root, &artist.path))
        .collect()
}

fn albums(root: &Path, music: &ResolvedMusic) -> Vec<String> {
    music
        .albums
        .iter()
        .map(|album| relative(root, &album.path))
        .collect()
}

/// `<track> in <album>` for every track.
fn tracks(root: &Path, music: &ResolvedMusic) -> Vec<String> {
    music
        .tracks
        .iter()
        .map(|track| {
            let album = track
                .album
                .as_deref()
                .map_or_else(|| "-".to_owned(), |album| relative(root, album));
            format!("{} in {album}", relative(root, &track.path))
        })
        .collect()
}

#[tokio::test]
async fn a_lidarr_library() {
    let (_dir, root, found) = music(&[
        "Daft Punk/artist.nfo",
        "Daft Punk/folder.jpg",
        "Daft Punk/Discovery (2001)/album.nfo",
        "Daft Punk/Discovery (2001)/01 - One More Time.flac",
        "Daft Punk/Discovery (2001)/02 - Aerodynamic.flac",
        "Daft Punk/Discovery (2001)/Discovery.cue",
        "Pink Floyd/The Wall (1979)/CD1/01 - In the Flesh.flac",
        "Pink Floyd/The Wall (1979)/CD2/01 - Hey You.flac",
    ])
    .await;
    assert_eq!(
        artists(&root, &found),
        ["Daft Punk", "Pink Floyd"],
        "artists"
    );
    assert_eq!(
        albums(&root, &found),
        ["Daft Punk/Discovery (2001)", "Pink Floyd/The Wall (1979)"],
        "albums; disc folders are not albums"
    );
    let discovery = &found.albums[0];
    assert_eq!(
        (discovery.name.as_str(), discovery.production_year),
        ("Discovery", Some(2001)),
        "album name"
    );
    assert_eq!(
        discovery.artist,
        Some(root.join("Daft Punk")),
        "artist folder"
    );
    assert!(discovery.nfo.is_some(), "album.nfo");
    assert!(found.artists[0].nfo.is_some(), "artist.nfo");
    assert!(found.artists[1].nfo.is_none(), "no artist.nfo");
    assert_eq!(
        tracks(&root, &found),
        [
            "Daft Punk/Discovery (2001)/01 - One More Time.flac in Daft Punk/Discovery (2001)",
            "Daft Punk/Discovery (2001)/02 - Aerodynamic.flac in Daft Punk/Discovery (2001)",
            "Pink Floyd/The Wall (1979)/CD1/01 - In the Flesh.flac in Pink Floyd/The Wall (1979)",
            "Pink Floyd/The Wall (1979)/CD2/01 - Hey You.flac in Pink Floyd/The Wall (1979)",
        ],
        "tracks with their albums; the cue sheet is no track"
    );
}

#[tokio::test]
async fn release_type_folders_and_loose_files() {
    let (_dir, root, found) = music(&[
        "Artist A/Singles/Song (2020)/01 Song.mp3",
        "Artist A/Albums/First (2018)/01 Intro.mp3",
        "Loose Track.mp3",
        "Various/Mix (2005)/01 A.mp3",
        "Various/Mix (2005)/Bonus/01 B.mp3",
    ])
    .await;
    assert_eq!(
        artists(&root, &found),
        ["Artist A", "Various"],
        "a release-type folder or an album folder makes an artist"
    );
    assert_eq!(
        albums(&root, &found),
        [
            "Artist A/Albums/First (2018)",
            "Artist A/Singles/Song (2020)",
            "Various/Mix (2005)"
        ],
        "albums under release-type folders"
    );
    let loose = found
        .tracks
        .iter()
        .find(|track| track.path.ends_with("Loose Track.mp3"))
        .expect("loose track");
    assert_eq!(
        (loose.album.as_ref(), loose.artist.as_ref()),
        (None, None),
        "outside albums"
    );
    let first = found
        .tracks
        .iter()
        .find(|track| track.path.ends_with("01 Intro.mp3"))
        .expect("track");
    assert_eq!(
        first.artist,
        Some(root.join("Artist A")),
        "artist through Albums/"
    );
}

#[tokio::test]
async fn folders_without_direct_music() {
    let (_dir, root, found) = music(&[
        "Box/Disc 1/01 A.flac",
        "Box/Live Set/01 B.flac",
        "Compilation/Part 1/Disc 1/01 C.flac",
    ])
    .await;
    assert_eq!(
        artists(&root, &found),
        ["Box"],
        "an album inside makes an artist; disc-named folders are not looked into"
    );
    assert_eq!(
        albums(&root, &found),
        ["Box/Disc 1", "Box/Live Set", "Compilation/Part 1"],
        "under an artist any folder with audio is an album, disc names included"
    );
}

#[tokio::test]
async fn artist_nfo_and_mixed_subfolders() {
    let (_dir, root, found) = music(&[
        "Solo/artist.nfo",
        "Solo/01 Track.mp3",
        "Solo/Weird/CD1/01 A.mp3",
        "Solo/Weird/Bonus/01 B.mp3",
    ])
    .await;
    assert_eq!(
        artists(&root, &found),
        ["Solo"],
        "artist.nfo makes an artist"
    );
    assert_eq!(
        albums(&root, &found),
        ["Solo/Weird/Bonus", "Solo/Weird/CD1"],
        "a folder with a disc folder and another music folder is no album"
    );
}
