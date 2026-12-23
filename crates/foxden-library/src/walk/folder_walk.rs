//! `walk`: lists a library media folder's tree, marking what the resolver
//! ignore rules skip (`CoreResolutionIgnoreRule`, `DotIgnoreIgnoreRule`).
//!
//! A folder's `.ignore` rules come from the nearest `.ignore` file at or
//! above it (up to the file system root, as Jellyfin searches). A folder is
//! judged by the rules found from the folder itself, so a folder holding an
//! empty `.ignore` is skipped whole. Folders are read in parallel, within
//! the scan's `IoPermits`; a symbolic link back to a folder already listed
//! is not followed again. Extras folders below the top level are ignored
//! as items but still listed, since their files are the owner's extras.
//! A folder below the root that cannot be listed (whole) is in the tree as
//! empty and named in `FolderTree::unreadable`, so a scan knows its files
//! are not gone.

use std::collections::HashMap;
use std::collections::HashSet;
use std::io;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;

use chrono::DateTime;
use chrono::Utc;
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
    /// The folder could not be listed (whole); `entries` is empty.
    unreadable: bool,
}

/// Lists `root` and every folder below it that is not ignored.
///
/// # Errors
/// `root` cannot be read. Folders below it that cannot be read are logged,
/// listed as empty and named in the tree's `unreadable`.
pub async fn walk(root: &Path, options: WalkOptions) -> io::Result<FolderTree> {
    let first = list_folder(FolderJob {
        path: root.to_path_buf(),
        entry_parent: ParentKind::Library,
        inherited: nearest_ignore_above(root).await.map(Arc::new),
    })
    .await?;
    let mut visited = HashSet::from([tokio::fs::canonicalize(root).await?]);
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
            for job in child_jobs(&listing, &mut visited).await {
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
    Ok(FolderTree::new(root.to_path_buf(), folders, unreadable))
}

/// The folders to list next: kept folders not reached before.
async fn child_jobs(listing: &FolderListing, visited: &mut HashSet<PathBuf>) -> Vec<FolderJob> {
    let mut jobs = Vec::new();
    for entry in &listing.entries {
        let listed = !entry.ignored
            || listing.extras_folders.contains(&entry.path)
            || is_artwork_folder(entry);
        if !entry.is_directory || !listed {
            continue;
        }
        let Ok(canonical) = tokio::fs::canonicalize(&entry.path).await else {
            continue;
        };
        if visited.insert(canonical) {
            jobs.push(FolderJob {
                path: entry.path.clone(),
                entry_parent: ParentKind::Folder,
                inherited: listing.effective.clone(),
            });
        }
    }
    jobs
}

/// Lists a folder below the root; a failure leaves it empty and marked
/// unreadable (entries read before an error mid-listing are dropped too).
async fn read_or_empty(job: FolderJob) -> FolderListing {
    let path = job.path.clone();
    let effective = job.inherited.clone();
    match list_folder(job).await {
        Ok(listing) => listing,
        Err(error) => {
            tracing::warn!(folder = %path.display(), %error, "cannot read folder");
            FolderListing {
                path,
                entries: Vec::new(),
                skipped: false,
                effective,
                extras_folders: HashSet::new(),
                unreadable: true,
            }
        }
    }
}

async fn list_folder(job: FolderJob) -> io::Result<FolderListing> {
    let mut entries = Vec::new();
    let mut reader = tokio::fs::read_dir(&job.path).await?;
    let mut own_rules = None;
    while let Some(dir_entry) = reader.next_entry().await? {
        let entry = scanned_entry(dir_entry.path()).await;
        if !entry.is_directory && dir_entry.file_name() == IGNORE_FILE {
            own_rules = Some(Arc::new(read_rules(&entry.path).await));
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
        unreadable: false,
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

/// The entry at `path`, following symbolic links (a broken link is a
/// file).
async fn scanned_entry(path: PathBuf) -> ScannedEntry {
    let metadata = match tokio::fs::metadata(&path).await {
        Ok(metadata) => Some(metadata),
        Err(_) => tokio::fs::symlink_metadata(&path).await.ok(),
    };
    let is_directory = metadata.as_ref().is_some_and(std::fs::Metadata::is_dir);
    // A broken link's own metadata says "symlink", not "file".
    let is_file = metadata.as_ref().is_some_and(std::fs::Metadata::is_file);
    let length = if is_directory {
        0
    } else {
        metadata.as_ref().map_or(0, std::fs::Metadata::len)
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
async fn read_rules(path: &Path) -> DotIgnoreRules {
    let content = tokio::fs::read_to_string(path).await.unwrap_or_default();
    DotIgnoreRules::parse(&content)
}

/// The nearest `.ignore` file in a folder above `root`.
async fn nearest_ignore_above(root: &Path) -> Option<DotIgnoreRules> {
    for folder in root.ancestors().skip(1) {
        let candidate = folder.join(IGNORE_FILE);
        if tokio::fs::metadata(&candidate)
            .await
            .is_ok_and(|metadata| metadata.is_file())
        {
            return Some(read_rules(&candidate).await);
        }
    }
    None
}
