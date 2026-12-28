//! `walk`: listings, ignore marking, `.ignore` lookup, symlink loops.

use std::fs;
use std::path::Path;
use std::path::PathBuf;

use foxden_library::walk::FolderTree;
use foxden_library::walk::WalkOptions;
use foxden_library::walk::walk;
use tempfile::TempDir;

/// Creates `files` (paths relative to `base`; a trailing `/` makes a
/// folder) with `content` as each file's text.
fn create(base: &Path, files: &[(&str, &str)]) {
    for (relative, content) in files {
        let path = base.join(relative);
        if relative.ends_with('/') {
            fs::create_dir_all(&path).expect("folder");
        } else {
            fs::create_dir_all(path.parent().expect("parent")).expect("parent folder");
            fs::write(&path, content).expect("file");
        }
    }
}

/// `(name, ignored)` of a folder's entries.
fn names(tree: &FolderTree, folder: &Path) -> Vec<(String, bool)> {
    tree.entries(folder)
        .iter()
        .map(|entry| (entry.name(), entry.ignored))
        .collect()
}

fn pairs(expected: &[(&str, bool)]) -> Vec<(String, bool)> {
    expected
        .iter()
        .map(|(name, ignored)| ((*name).to_owned(), *ignored))
        .collect()
}

async fn walked(root: &Path) -> FolderTree {
    walk(root, WalkOptions::default()).await.expect("walk")
}

fn library() -> (TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().join("movies");
    create(
        &root,
        &[
            ("Heat (1995)/Heat (1995).mkv", "video"),
            ("Heat (1995)/movie.nfo", "<movie/>"),
            ("Heat (1995)/extrafanart/fanart1.jpg", "jpg"),
            ("Heat (1995)/Trailers/trailer.mkv", "video"),
            ("Heat (1995)/theme.mp3", "audio"),
            ("Heat (1995)/movie.sample.mkv", "video"),
            ("Extras/", ""),
            (".hidden", ""),
        ],
    );
    (dir, root)
}

#[tokio::test]
async fn entries_are_listed_and_marked() {
    let (_dir, root) = library();
    let tree = walked(&root).await;
    assert_eq!(
        names(&tree, &root),
        pairs(&[(".hidden", true), ("Extras", false), ("Heat (1995)", false)]),
        "top level: extras folders are kept there"
    );
    let movie = root.join("Heat (1995)");
    assert_eq!(
        names(&tree, &movie),
        pairs(&[
            ("Heat (1995).mkv", false),
            ("Trailers", true),
            ("extrafanart", true),
            ("movie.nfo", false),
            ("movie.sample.mkv", true),
            ("theme.mp3", true),
        ]),
        "below it: extras, samples, artwork folders, theme songs"
    );
    assert!(
        tree.contains(&root.join("Extras")),
        "top-level folder listed"
    );
    assert!(
        tree.contains(&movie.join("extrafanart")),
        "artwork folders listed, though ignored"
    );
    assert_eq!(
        names(&tree, &movie.join("Trailers")),
        pairs(&[("trailer.mkv", false)]),
        "extras folders are listed for their owner"
    );
    let video = &tree.entries(&movie)[0];
    assert_eq!(video.length, 5, "length");
    assert!(video.modified.is_some(), "modified");
    let resolvable: Vec<String> = tree.resolvable(&movie).map(|entry| entry.name()).collect();
    assert_eq!(resolvable, ["Heat (1995).mkv", "movie.nfo"], "resolvable");
}

#[tokio::test]
async fn nearest_ignore_file_wins() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().join("lib");
    create(
        dir.path(),
        &[
            (".ignore", "*.txt"),
            ("lib/notes.txt", ""),
            ("lib/a.mkv", ""),
            ("lib/Skipped/.ignore", ""),
            ("lib/Skipped/a.mkv", ""),
            ("lib/Nfo/.ignore", "*.nfo\n"),
            ("lib/Nfo/x.nfo", ""),
            ("lib/Nfo/x.mkv", ""),
            ("lib/Nfo/x.txt", ""),
            ("lib/Nfo/Sub/y.nfo", ""),
            ("lib/Nfo/Own/.ignore", "# nothing"),
            ("lib/Nfo/Own/z.nfo", ""),
        ],
    );
    let tree = walked(&root).await;
    assert_eq!(
        names(&tree, &root),
        pairs(&[
            ("Nfo", false),
            ("Skipped", true),
            ("a.mkv", false),
            ("notes.txt", true)
        ]),
        "rules above the root apply; an empty .ignore skips its folder"
    );
    assert!(
        !tree.contains(&root.join("Skipped")),
        "skipped folder not listed"
    );
    let nfo = root.join("Nfo");
    assert_eq!(
        names(&tree, &nfo),
        pairs(&[
            (".ignore", true),
            ("Own", false),
            ("Sub", false),
            ("x.mkv", false),
            ("x.nfo", true),
            ("x.txt", false),
        ]),
        "the folder's own file replaces the one above"
    );
    assert_eq!(
        names(&tree, &nfo.join("Sub")),
        pairs(&[("y.nfo", true)]),
        "inherited"
    );
    assert_eq!(
        names(&tree, &nfo.join("Own")),
        pairs(&[(".ignore", true), ("z.nfo", false)]),
        "nearest file only"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn symlink_loops_end() {
    let (dir, root) = library();
    let outside = dir.path().join("outside");
    create(&outside, &[("Linked/video.mkv", "")]);
    std::os::unix::fs::symlink(&root, root.join("Heat (1995)/loop")).expect("loop link");
    std::os::unix::fs::symlink(outside.join("Linked"), root.join("Linked")).expect("link");
    let tree = walked(&root).await;
    let linked = root.join("Linked");
    assert_eq!(
        names(&tree, &linked),
        pairs(&[("video.mkv", false)]),
        "followed"
    );
    assert!(
        !tree.contains(&root.join("Heat (1995)/loop")),
        "loop not entered"
    );
    assert_eq!(
        tree.folder_count(),
        6,
        "root, Extras, the movie, its Trailers and extrafanart, Linked"
    );
}

#[tokio::test]
async fn parallelism_does_not_change_the_result() {
    let (_dir, root) = library();
    let serial = walk(
        &root,
        WalkOptions {
            permits: foxden_library::IoPermits::new(1),
            only: None,
        },
    )
    .await
    .expect("walk");
    let parallel = walk(
        &root,
        WalkOptions {
            permits: foxden_library::IoPermits::new(16),
            only: None,
        },
    )
    .await
    .expect("walk");
    assert_eq!(serial, parallel, "same tree");
}

#[tokio::test]
async fn a_walk_limited_to_some_entries_lists_only_them() {
    let (dir, root) = library();
    let heat = root.join("Heat (1995)");
    let limited = |folder: PathBuf| WalkOptions {
        only: Some(vec![folder]),
        ..WalkOptions::default()
    };
    let tree = walk(&root, limited(heat.clone())).await.expect("walk");
    assert_eq!(
        names(&tree, &root),
        pairs(&[("Heat (1995)", false)]),
        "the root's other entries left out"
    );
    assert_eq!(
        tree.entries(&heat),
        walked(&root).await.entries(&heat),
        "listed below as a whole walk lists it"
    );
    assert!(!tree.contains(&root.join("Extras")), "not listed");
    assert!(!tree.root_was_empty(), "the root holds more");
    let gone = walk(&root, limited(root.join("Gone"))).await.expect("walk");
    assert!(
        gone.entries(&root).is_empty() && !gone.root_was_empty(),
        "a folder gone from a media folder that holds others"
    );
    let empty = dir.path().join("empty");
    fs::create_dir_all(&empty).expect("folder");
    assert!(walked(&empty).await.root_was_empty(), "nothing in it");
}

#[tokio::test]
async fn a_missing_root_is_an_error() {
    let dir = tempfile::tempdir().expect("temp dir");
    assert!(
        walk(&dir.path().join("nope"), WalkOptions::default())
            .await
            .is_err(),
        "error"
    );
}

#[tokio::test]
async fn a_folder_that_cannot_be_listed_is_named() {
    use std::os::unix::fs::PermissionsExt;

    let (_dir, root) = library();
    let locked = root.join("Heat (1995)");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).expect("lock");
    if fs::read_dir(&locked).is_ok() {
        // Running as root: permissions do not stop the listing.
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).expect("unlock");
        return;
    }
    let tree = walked(&root).await;
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).expect("unlock");
    assert_eq!(tree.unreadable(), std::slice::from_ref(&locked), "named");
    assert!(tree.entries(&locked).is_empty(), "listed as empty");
    assert!(
        walked(&root).await.unreadable().is_empty(),
        "readable again"
    );
}

#[tokio::test]
async fn a_folder_whose_entries_cannot_be_looked_up_is_named() {
    use std::os::unix::fs::PermissionsExt;

    let (_dir, root) = library();
    let locked = root.join("Heat (1995)");
    // Readable but not searchable: listed, its entries not looked up.
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o444)).expect("lock");
    if fs::metadata(locked.join("movie.nfo")).is_ok() {
        // Running as root: permissions do not stop the lookup.
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).expect("unlock");
        return;
    }
    let tree = walked(&root).await;
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).expect("unlock");
    assert_eq!(tree.unreadable(), std::slice::from_ref(&locked), "named");
    let movie = tree
        .entry(&locked.join("Heat (1995).mkv"))
        .expect("still listed");
    assert!(
        !movie.is_file && !movie.is_directory,
        "neither a file nor a folder: {movie:?}"
    );
    assert!(
        walked(&root).await.unreadable().is_empty(),
        "readable again"
    );
}

#[tokio::test]
async fn a_link_that_cannot_be_followed_names_its_folder() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new().expect("temp dir");
    let root = dir.path().join("library");
    let elsewhere = dir.path().join("elsewhere");
    create(&root, &[("Folder/b.mkv", "video")]);
    create(&elsewhere, &[("a.mkv", "video")]);
    std::os::unix::fs::symlink(elsewhere.join("a.mkv"), root.join("Folder/a.mkv")).expect("link");
    std::os::unix::fs::symlink(root.join("gone.mkv"), root.join("Folder/c.mkv"))
        .expect("broken link");
    fs::set_permissions(&elsewhere, fs::Permissions::from_mode(0o000)).expect("lock");
    if fs::metadata(elsewhere.join("a.mkv")).is_ok() {
        // Running as root: permissions do not stop the lookup.
        fs::set_permissions(&elsewhere, fs::Permissions::from_mode(0o755)).expect("unlock");
        return;
    }
    let tree = walked(&root).await;
    fs::set_permissions(&elsewhere, fs::Permissions::from_mode(0o755)).expect("unlock");
    let folder = root.join("Folder");
    assert_eq!(
        tree.unreadable(),
        std::slice::from_ref(&folder),
        "the link's folder (a broken link alone names none)"
    );
    assert_eq!(
        tree.files(&folder),
        Some(vec![folder.join("b.mkv").to_string_lossy().into_owned()]),
        "the readable file is still a file"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn files_are_told_from_links_and_folders() {
    let dir = TempDir::new().expect("temp dir");
    let root = dir.path().join("library");
    create(&root, &[("b.srt", ""), ("Folder/", "")]);
    std::os::unix::fs::symlink(root.join("b.srt"), root.join("a.srt")).expect("link");
    std::os::unix::fs::symlink(root.join("gone.srt"), root.join("c.srt")).expect("broken link");
    std::os::unix::fs::symlink(root.join("Folder"), root.join("d")).expect("folder link");
    let tree = walked(&root).await;
    let named = |name: &str| root.join(name).to_string_lossy().into_owned();
    assert_eq!(
        tree.files(&root),
        Some(vec![named("a.srt"), named("b.srt")]),
        "files and links to them only"
    );
    assert_eq!(tree.files(&root.join("elsewhere")), None, "not listed");
    for name in ["a.srt", "b.srt", "c.srt", "d", "Folder"] {
        let entry = tree.entry(&root.join(name)).expect("found by path");
        assert_eq!(entry.name(), name);
    }
    assert!(tree.entry(&root.join("e.srt")).is_none());
}
