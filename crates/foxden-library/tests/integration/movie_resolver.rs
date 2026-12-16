//! `resolve_movies` on Radarr-style folders.

use std::fs;
use std::path::Path;
use std::path::PathBuf;

use foxden_core::ExtraType;
use foxden_library::resolve;
use foxden_library::resolve::ResolvedMovie;
use foxden_library::walk::WalkOptions;
use foxden_library::walk::walk;
use tempfile::TempDir;

/// A movies media folder holding `files` (relative paths).
async fn movies(files: &[&str]) -> (TempDir, PathBuf, Vec<ResolvedMovie>) {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().join("movies");
    fs::create_dir_all(&root).expect("root");
    for relative in files {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        fs::write(&path, "x").expect("file");
    }
    let tree = walk(&root, WalkOptions::default()).await.expect("walk");
    let found = resolve::resolve_movies(&tree);
    (dir, root, found)
}

fn relative<'a>(root: &Path, path: &'a Path) -> &'a Path {
    path.strip_prefix(root).expect("below the root")
}

#[tokio::test]
async fn a_radarr_movie_folder() {
    let (_dir, root, found) = movies(&[
        "Heat (1995)/Heat (1995).mkv",
        "Heat (1995)/Heat (1995).nfo",
        "Heat (1995)/poster.jpg",
        "Heat (1995)/trailer.mp4",
        "Heat (1995)/theme.mp3",
        "Heat (1995)/Heat (1995) - sample.mkv",
        "Heat (1995)/Trailers/Teaser.mkv",
        "Heat (1995)/Featurettes/Making Of.mkv",
        "Heat (1995)/extrafanart/fanart1.jpg",
        "Heat (1995)/sample.mkv",
    ])
    .await;
    assert_eq!(found.len(), 1, "one movie: {found:?}");
    let movie = &found[0];
    assert_eq!(
        relative(&root, &movie.path),
        Path::new("Heat (1995)/Heat (1995).mkv"),
        "path"
    );
    assert_eq!(
        movie.folder.as_deref(),
        Some(root.join("Heat (1995)").as_path()),
        "own folder"
    );
    assert_eq!(
        (movie.name.as_str(), movie.production_year),
        ("Heat", Some(1995)),
        "name, year"
    );
    assert_eq!(
        movie.nfo.as_deref().map(|nfo| relative(&root, nfo)),
        Some(Path::new("Heat (1995)/Heat (1995).nfo")),
        "the video's NFO"
    );
    let extras: Vec<(&Path, ExtraType)> = movie
        .extras
        .iter()
        .map(|extra| (relative(&root, &extra.path), extra.extra_type))
        .collect();
    assert_eq!(
        extras,
        [
            (
                Path::new("Heat (1995)/Featurettes/Making Of.mkv"),
                ExtraType::Featurette
            ),
            (
                Path::new("Heat (1995)/Trailers/Teaser.mkv"),
                ExtraType::Trailer
            ),
            (Path::new("Heat (1995)/theme.mp3"), ExtraType::ThemeSong),
            (Path::new("Heat (1995)/trailer.mp4"), ExtraType::Trailer),
        ],
        "extras folders and extra files"
    );
}

#[tokio::test]
async fn movie_nfo_comes_first() {
    let (_dir, root, found) = movies(&[
        "A (2001)/A (2001).mkv",
        "A (2001)/A (2001).nfo",
        "A (2001)/movie.nfo",
    ])
    .await;
    assert_eq!(
        found[0].nfo,
        Some(root.join("A (2001)/movie.nfo")),
        "movie.nfo"
    );
}

#[tokio::test]
async fn collection_folders_hold_movie_folders() {
    let (_dir, root, found) = movies(&[
        "Marvel/Iron Man (2008)/Iron Man (2008).mkv",
        "Marvel/Thor (2011)/Thor (2011).mkv",
        "Marvel/poster.jpg",
    ])
    .await;
    let folders: Vec<Option<&Path>> = found
        .iter()
        .map(|movie| {
            movie
                .folder
                .as_deref()
                .map(|folder| relative(&root, folder))
        })
        .collect();
    assert_eq!(
        folders,
        [
            Some(Path::new("Marvel/Iron Man (2008)")),
            Some(Path::new("Marvel/Thor (2011)"))
        ],
        "two movies in their own folders"
    );
}

#[tokio::test]
async fn several_videos_make_a_mixed_folder() {
    let (_dir, root, found) = movies(&[
        "Loose/A (2001).mkv",
        "Loose/A (2001).nfo",
        "Loose/movie.nfo",
        "Loose/B.mp4",
        "Root Movie (1999).mkv",
    ])
    .await;
    let summary: Vec<(&Path, Option<&Path>, &str, Option<i32>)> = found
        .iter()
        .map(|movie| {
            (
                relative(&root, &movie.path),
                movie.nfo.as_deref().map(|nfo| relative(&root, nfo)),
                movie.name.as_str(),
                movie.production_year,
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            (
                Path::new("Loose/A (2001).mkv"),
                Some(Path::new("Loose/A (2001).nfo")),
                "A",
                Some(2001)
            ),
            (Path::new("Loose/B.mp4"), None, "B", None),
            (
                Path::new("Root Movie (1999).mkv"),
                None,
                "Root Movie",
                Some(1999)
            ),
        ],
        "a movie per file, no movie.nfo, names from the files"
    );
    assert!(
        found
            .iter()
            .all(|movie| movie.folder.is_none() && movie.extras.is_empty()),
        "mixed"
    );
}

#[tokio::test]
async fn a_video_beside_other_folders_is_mixed() {
    let (_dir, root, found) = movies(&["Box/Main.mkv", "Box/Other (2000)/Other (2000).mkv"]).await;
    let folders: Vec<(&Path, bool)> = found
        .iter()
        .map(|movie| (relative(&root, &movie.path), movie.folder.is_some()))
        .collect();
    assert_eq!(
        folders,
        [
            (Path::new("Box/Main.mkv"), false),
            (Path::new("Box/Other (2000)/Other (2000).mkv"), true)
        ],
        "the folder is not Main's own"
    );
}

#[tokio::test]
async fn ids_come_from_folder_and_file_tags() {
    let (_dir, _root, found) =
        movies(&["Heat (1995) {tmdb-949}/Heat (1995) [imdbid-tt0113277].mkv"]).await;
    let ids = &found[0].provider_ids;
    assert_eq!(ids.get("Tmdb"), Some("949"), "tmdb from the folder");
    assert_eq!(ids.get("Imdb"), Some("tt0113277"), "imdb from the file");
    assert_eq!(found[0].name, "Heat", "tags are not part of the name");
}

/// `MovieResolverTests.Resolve_GivenLocalAlternateVersion_ResolvesToVideo`.
#[tokio::test]
async fn resolve_given_local_alternate_version_resolves_to_video() {
    let (_dir, _root, found) =
        movies(&["Black Panther (2018)/Black Panther (2018) - 1080p 3D.mk3d"]).await;
    assert_eq!(found.len(), 1, "resolved: {found:?}");
    assert_eq!(found[0].name, "Black Panther", "named after the folder");
}

#[tokio::test]
async fn top_level_files_and_folders() {
    let (_dir, root, found) =
        movies(&["Lonely (2003).mkv", "Trailers/Up (2009)/Up (2009).mkv"]).await;
    let summary: Vec<(&Path, bool)> = found
        .iter()
        .map(|movie| (relative(&root, &movie.path), movie.folder.is_some()))
        .collect();
    assert_eq!(
        summary,
        [
            (Path::new("Lonely (2003).mkv"), false),
            (Path::new("Trailers/Up (2009)/Up (2009).mkv"), true),
        ],
        "a file at the top is mixed; a top-level extras name is a plain folder"
    );
}

#[tokio::test]
async fn the_folder_tag_wins_over_the_file_tag() {
    let (_dir, _root, found) = movies(&["Heat (1995) {tmdb-949}/Heat (1995) {tmdb-1}.mkv"]).await;
    assert_eq!(
        found[0].provider_ids.get("Tmdb"),
        Some("949"),
        "folder first"
    );
}

#[tokio::test]
async fn a_lone_file_at_the_top_is_not_in_its_own_folder() {
    let (_dir, _root, found) = movies(&["Lonely (2003).mkv"]).await;
    assert_eq!(found.len(), 1, "found");
    assert_eq!(
        found[0].folder, None,
        "the media folder is no movie's folder"
    );
}
