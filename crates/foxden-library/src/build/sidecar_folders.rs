//! `SidecarFolders`: where a scan looks for each video's and track's
//! sidecar files, and what it finds there.

use std::collections::HashMap;
use std::path::Path;
use std::path::PathBuf;

use foxden_core::MediaType;
use foxden_core::ServerPaths;
use foxden_os::background;

use crate::build::ScannedItem;
use crate::build::sidecar_streams;
use crate::build::sidecar_streams::Sidecars;
use crate::build::stem_index::StemIndex;
use crate::walk::FolderTree;

/// Where to look for one video's or track's sidecars.
struct SidecarFolders {
    /// The file's position in the scan.
    index: usize,
    media: MediaType,
    path: String,
    folder: PathBuf,
    metadata: PathBuf,
    /// Sidecars left out (ADR 0023).
    hidden: Vec<String>,
}

/// The sidecars of the scan's videos and tracks, by position in `items`:
/// their folders and internal metadata folders listed once each (from
/// `walked` when the walk listed them, else on a blocking thread).
pub(crate) async fn find_sidecars(
    items: &[ScannedItem],
    metadata_dir: &Path,
    walked: &[FolderTree],
) -> HashMap<usize, Sidecars> {
    let mut videos = Vec::new();
    for (index, scanned) in items.iter().enumerate() {
        let item = &scanned.item;
        let Some(media @ (MediaType::Video | MediaType::Audio)) = item.media_type else {
            continue;
        };
        let Some(path) = item.path.clone() else {
            continue;
        };
        let Some(folder) = Path::new(&path).parent().map(Path::to_path_buf) else {
            continue;
        };
        let metadata = ServerPaths::item_metadata_dir(metadata_dir, item.id);
        let hidden = item
            .file
            .as_ref()
            .map(|file| file.hidden_sidecars.clone())
            .unwrap_or_default();
        videos.push(SidecarFolders {
            index,
            media,
            path,
            folder,
            metadata,
            hidden,
        });
    }
    let mut listed = HashMap::new();
    for video in &videos {
        if listed.contains_key(&video.folder) {
            continue;
        }
        let files = walked.iter().find_map(|tree| tree.files(&video.folder));
        if let Some(files) = files {
            listed.insert(video.folder.clone(), files);
        }
    }
    let found = background::spawn_blocking(move || {
        let mut folders = Vec::new();
        for video in &videos {
            folders.push(video.folder.clone());
            folders.push(video.metadata.clone());
        }
        let listings = sidecar_streams::list_folders(folders, listed);
        // Each listing indexed once: a video takes only the files named
        // like it as candidates, not every file of a large flat folder.
        let mut indexes: HashMap<&Path, StemIndex> = HashMap::with_capacity(listings.len());
        for (folder, files) in &listings {
            indexes.insert(folder.as_path(), StemIndex::new(files));
        }
        let mut found = HashMap::new();
        for video in videos {
            let mut candidates: Vec<String> = Vec::new();
            for folder in [&video.folder, &video.metadata] {
                let (Some(files), Some(stems)) =
                    (listings.get(folder), indexes.get(folder.as_path()))
                else {
                    continue;
                };
                for position in stems.starting_like(&video.path) {
                    let candidate = &files[position];
                    // Sidecars an administrator deleted stay out (ADR 0023).
                    if !video.hidden.contains(candidate) {
                        candidates.push(candidate.clone());
                    }
                }
            }
            let (index, path) = (video.index, video.path);
            let sidecars = if video.media == MediaType::Audio {
                Sidecars::find_lyrics(&path, &candidates)
            } else {
                Sidecars::find(&path, &candidates)
            };
            if sidecars != Sidecars::default() {
                found.insert(index, sidecars);
            }
        }
        found
    })
    .await;
    found.unwrap_or_default()
}
