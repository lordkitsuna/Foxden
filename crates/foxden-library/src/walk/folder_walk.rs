//! `walk`: lists a library media folder's tree, marking what the resolver
//! ignore rules skip (`CoreResolutionIgnoreRule`, `DotIgnoreIgnoreRule`).
//!
//! A folder's `.ignore` rules come from the nearest `.ignore` file at or
//! above it (up to the file system root, as Jellyfin searches). A folder is
//! judged by the rules found from the folder itself, so a folder holding an
//! empty `.ignore` is skipped whole. Folders are read in parallel, within
//! the scan's `IoPermits`, each listed and its entries looked up in one
//! blocking task; a folder reached again (the same device and inode,
//! through a symbolic link) is not listed again. Extras folders below the
//! top level are ignored as items but still listed, since their files are
//! the owner's extras. A folder below the root that cannot be listed
//! (whole) is in the tree as empty and named in `FolderTree::unreadable`,
//! so a scan knows its files are not gone; so is a folder (the root
//! included) holding an entry whose lookup failed (permission denied, an
//! I/O error, a stale network handle), which stays in its listing as
//! neither a file nor a folder. A walk limited to some entries
//! of the root (`WalkOptions::only`) leaves the root's other entries out
//! of the tree, and does not list below them.

use std::collections::HashMap;
use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;

use chrono::DateTime;
use chrono::Utc;
use foxden_os::background;
use tokio::task::JoinSet;

use crate::IoPermits;
use crate::ignore::DotIgnoreRules;
use crate::ignore::ParentKind;
use crate::walk::FolderTree;
use crate::walk::ScannedEntry;

const IGNORE_FILE: &str = ".ignore";

/// How a walk runs.
#[derive(Debug, Clone, Default)]
pub struct WalkOptions {
    /// The file operations it may run at once (one per folder listed).
    pub permits: IoPermits,
    /// Only these entries of the root are listed and walked (the
    /// top-level folders the library monitor saw change); none walks the
    /// whole tree.
    pub only: Option<Vec<PathBuf>>,
}

/// What tells a folder from the others when links lead to it again.
#[cfg(unix)]
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct FolderKey {
    device: u64,
    inode: u64,
}

/// What tells a folder from the others when links lead to it again.
#[cfg(not(unix))]
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct FolderKey {
    canonical: PathBuf,
}

/// A folder to list.
struct FolderJob {
    path: PathBuf,
    /// `Library` for the walk's root (its entries are top level).
    entry_parent: ParentKind,
    inherited: Option<Arc<DotIgnoreRules>>,
}

/// A listed folder.
struct FolderListing {
    path: PathBuf,
    entries: Vec<ScannedEntry>,
    /// The folder's own `.ignore` rules skip it.
    skipped: bool,
    effective: Option<Arc<DotIgnoreRules>>,
    /// Folders ignored only as extras folders (still listed).
    extras_folders: HashSet<PathBuf>,
    /// The key of each folder among the entries.
    folder_keys: HashMap<PathBuf, FolderKey>,
    /// The folder could not be listed (whole; `entries` is empty), or an
    /// entry in it could not be looked up.
    unreadable: bool,
    /// The folder held nothing, entries left out by `only` included.
    empty: bool,
}

/// What the walk's root gave: its listing and its key.
struct RootListing {
    listing: FolderListing,
    key: Option<FolderKey>,
}

/// Lists `root` and every folder below it that is not ignored.
///
/// # Errors
/// `root` cannot be read. Folders below it that cannot be read are logged,
/// listed as empty and named in the tree's `unreadable`, as are folders
/// (the root included) with an entry that cannot be looked up.
pub async fn walk(root: &Path, options: WalkOptions) -> io::Result<FolderTree> {
    let root_path = root.to_path_buf();
    let only: Option<HashSet<PathBuf>> = options.only.map(|folders| folders.into_iter().collect());
    let listed = background::spawn_blocking(move || list_root(root_path, only.as_ref()))
        .await
        .map_err(io::Error::other)?;
    let RootListing {
        listing: first,
        key: root_key,
    } = listed?;
    let root_empty = first.empty;
    let mut visited: HashSet<FolderKey> = root_key.into_iter().collect();
    let mut folders = HashMap::new();
    let mut skipped_folders = HashSet::new();
    let mut unreadable = Vec::new();
    let mut tasks = JoinSet::new();
    let mut pending = vec![first];
    loop {
        for listing in pending.drain(..) {
            if listing.unreadable {
                unreadable.push(listing.path.clone());
            }
            if listing.skipped {
                skipped_folders.insert(listing.path);
                continue;
            }
            for job in child_jobs(&listing, &mut visited) {
                let permits = options.permits.clone();
                tasks.spawn(async move {
                    let _permit = permits.acquire().await;
                    read_or_empty(job).await
                });
            }
            folders.insert(listing.path, listing.entries);
        }
        match tasks.join_next().await {
            Some(joined) => pending.push(joined.map_err(io::Error::other)?),
            None => break,
        }
    }
    for entries in folders.values_mut() {
        for entry in entries.iter_mut() {
            if skipped_folders.contains(&entry.path) {
                entry.ignored = true;
            }
        }
    }
    Ok(FolderTree::new(
        root.to_path_buf(),
        folders,
        unreadable,
        root_empty,
    ))
}

/// The root's listing (with the `.ignore` rules above it) and its key.
/// Blocking.
fn list_root(root: PathBuf, only: Option<&HashSet<PathBuf>>) -> io::Result<RootListing> {
    let job = FolderJob {
        inherited: nearest_ignore_above(&root).map(Arc::new),
        path: root,
        entry_parent: ParentKind::Library,
    };
    let listing = list_folder(job, only)?;
    let metadata = fs::metadata(&listing.path)?;
    let key = folder_key(&listing.path, &metadata);
    Ok(RootListing { listing, key })
}

/// The folders to list next: kept folders not reached before.
fn child_jobs(listing: &FolderListing, visited: &mut HashSet<FolderKey>) -> Vec<FolderJob> {
    let mut jobs = Vec::new();
    for entry in &listing.entries {
        let listed = !entry.ignored
            || listing.extras_folders.contains(&entry.path)
            || is_artwork_folder(entry);
        if !entry.is_directory || !listed {
            continue;
        }
        let Some(key) = listing.folder_keys.get(&entry.path) else {
            continue;
        };
        if visited.insert(key.clone()) {
            jobs.push(FolderJob {
                path: entry.path.clone(),
                entry_parent: ParentKind::Folder,
                inherited: listing.effective.clone(),
            });
        }
    }
    jobs
}

/// Lists a folder below the root on a blocking thread; a failure leaves
/// it empty and marked unreadable (entries read before an error
/// mid-listing are dropped too).
async fn read_or_empty(job: FolderJob) -> FolderListing {
    let path = job.path.clone();
    let effective = job.inherited.clone();
    let listed = background::spawn_blocking(move || list_folder(job, None))
        .await
        .unwrap_or_else(|error| Err(io::Error::other(error)));
    match listed {
        Ok(listing) => listing,
        Err(error) => {
            tracing::warn!(folder = %path.display(), %error, "cannot read folder");
            FolderListing {
                path,
                entries: Vec::new(),
                skipped: false,
                effective,
                extras_folders: HashSet::new(),
                folder_keys: HashMap::new(),
                unreadable: true,
                empty: true,
            }
        }
    }
}

/// Lists a folder and looks up each entry (one lookup each, following
/// links), keeping only the entries in `only` when given, and the
/// folder's `.ignore` file, whose rules apply all the same. Blocking.
fn list_folder(job: FolderJob, only: Option<&HashSet<PathBuf>>) -> io::Result<FolderListing> {
    let mut entries = Vec::new();
    let mut folder_keys = HashMap::new();
    let mut own_rules = None;
    let mut empty = true;
    let mut lookup_failed = false;
    for dir_entry in fs::read_dir(&job.path)? {
        let dir_entry = dir_entry?;
        empty = false;
        let path = dir_entry.path();
        let is_ignore_file = dir_entry.file_name() == IGNORE_FILE;
        if !is_ignore_file && only.is_some_and(|kept| !kept.contains(&path)) {
            continue;
        }
        let metadata = match entry_metadata(&dir_entry, &path) {
            Ok(metadata) => metadata,
            Err(error) => {
                tracing::warn!(
                    entry = %path.display(),
                    %error,
                    "cannot look up entry; the scan removes nothing"
                );
                lookup_failed = true;
                None
            }
        };
        let entry = scanned_entry(path, metadata.as_ref());
        if entry.is_directory
            && let Some(key) = metadata
                .as_ref()
                .and_then(|metadata| folder_key(&entry.path, metadata))
        {
            folder_keys.insert(entry.path.clone(), key);
        }
        if !entry.is_directory && is_ignore_file {
            own_rules = Some(Arc::new(read_rules(&entry.path)));
        }
        entries.push(entry);
    }
    let effective = own_rules.or(job.inherited);
    let skipped = job.entry_parent == ParentKind::Folder
        && effective
            .as_ref()
            .is_some_and(|rules| rules.is_ignored(&job.path.to_string_lossy(), true));
    for entry in &mut entries {
        let path = entry.path.to_string_lossy();
        entry.ignored = crate::ignore::is_core_ignored(&path, entry.is_directory, job.entry_parent)
            || (!entry.is_directory
                && effective
                    .as_ref()
                    .is_some_and(|rules| rules.is_ignored(&path, false)));
    }
    entries.sort_by(|left, right| left.path.cmp(&right.path));
    let extras_folders = entries
        .iter()
        .filter(|entry| entry.ignored && is_extras_folder(entry))
        .map(|entry| entry.path.clone())
        .collect();
    Ok(FolderListing {
        path: job.path,
        entries,
        skipped,
        effective,
        extras_folders,
        folder_keys,
        unreadable: lookup_failed,
        empty,
    })
}

/// `extrafanart` (backdrops) and `metadata` (episode thumbnails): ignored
/// by the resolvers, listed for artwork discovery.
fn is_artwork_folder(entry: &ScannedEntry) -> bool {
    entry.is_directory
        && ["extrafanart", "metadata"]
            .iter()
            .any(|name| entry.name().eq_ignore_ascii_case(name))
}

/// A folder named like an extras folder that no ignore pattern skips.
fn is_extras_folder(entry: &ScannedEntry) -> bool {
    entry.is_directory
        && foxden_naming::extras::folder_extra_type(&entry.name()).is_some()
        && !crate::ignore::is_ignored_path(&entry.path.to_string_lossy())
}

/// The metadata of a listed entry, following a symbolic link (a broken
/// link keeps its own); none for an entry gone since the listing.
/// Blocking.
///
/// # Errors
/// The lookup failed otherwise (permission denied, an I/O error, a stale
/// network handle): the entry may still be there.
fn entry_metadata(entry: &fs::DirEntry, path: &Path) -> io::Result<Option<fs::Metadata>> {
    // The listing gives the file type without a lookup; for anything but
    // a link, the entry's own metadata is the followed one.
    let plain = entry.file_type().is_ok_and(|kind| !kind.is_symlink());
    let followed = if plain {
        entry.metadata()
    } else {
        fs::metadata(path)
    };
    match followed {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if plain => none_if_gone(error),
        // A broken link: its target, or a folder on the way, is missing,
        // or the links loop (that answer never changes, so it must not
        // stop removals in the library on every scan).
        Err(error) if is_missing(&error) || foxden_os::path_errors::is_link_loop(&error) => {
            match fs::symlink_metadata(path) {
                Ok(metadata) => Ok(Some(metadata)),
                Err(error) => none_if_gone(error),
            }
        }
        Err(error) => Err(error),
    }
}

/// `Ok(None)` when `error` says the entry is gone, else the error.
fn none_if_gone(error: io::Error) -> io::Result<Option<fs::Metadata>> {
    if error.kind() == io::ErrorKind::NotFound {
        Ok(None)
    } else {
        Err(error)
    }
}

/// The path, or a folder on the way to it, does not exist.
fn is_missing(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

/// The folder's device and inode.
#[cfg(unix)]
fn folder_key(_path: &Path, metadata: &fs::Metadata) -> Option<FolderKey> {
    use std::os::unix::fs::MetadataExt;

    Some(FolderKey {
        device: metadata.dev(),
        inode: metadata.ino(),
    })
}

/// The folder's canonical path. Blocking.
#[cfg(not(unix))]
fn folder_key(path: &Path, _metadata: &fs::Metadata) -> Option<FolderKey> {
    fs::canonicalize(path)
        .ok()
        .map(|canonical| FolderKey { canonical })
}

/// The entry at `path` with its (followed) `metadata`; a broken link is a
/// file.
fn scanned_entry(path: PathBuf, metadata: Option<&fs::Metadata>) -> ScannedEntry {
    let is_directory = metadata.is_some_and(fs::Metadata::is_dir);
    // A broken link's own metadata says "symlink", not "file".
    let is_file = metadata.is_some_and(fs::Metadata::is_file);
    let length = if is_directory {
        0
    } else {
        metadata.map_or(0, fs::Metadata::len)
    };
    // Microseconds, as PostgreSQL stores them (sqlx truncates), so times
    // read back compare equal to fresh ones.
    let modified = metadata
        .and_then(|metadata| metadata.modified().ok())
        .map(|time| {
            use chrono::SubsecRound;

            DateTime::<Utc>::from(time).trunc_subsecs(6)
        });
    ScannedEntry {
        path,
        is_directory,
        is_file,
        length,
        modified,
        ignored: false,
    }
}

/// A `.ignore` file's rules; unreadable files read as empty, which
/// ignores everything, as Jellyfin does for empty and broken files.
/// Blocking.
fn read_rules(path: &Path) -> DotIgnoreRules {
    let content = fs::read_to_string(path).unwrap_or_default();
    DotIgnoreRules::parse(&content)
}

/// The nearest `.ignore` file in a folder above `root`. Blocking.
fn nearest_ignore_above(root: &Path) -> Option<DotIgnoreRules> {
    for folder in root.ancestors().skip(1) {
        let candidate = folder.join(IGNORE_FILE);
        if fs::metadata(&candidate).is_ok_and(|metadata| metadata.is_file()) {
            return Some(read_rules(&candidate));
        }
    }
    None
}
