//! The trickplay folder of this run (ADR 0071): `TrickplayPath` from
//! `storage.toml`, or `<internal data>/trickplay`. The folder the sets are
//! in is recorded in `trickplay-root` in the internal data folder; when the
//! setting names another, the sets move there in the background after
//! start (`move_sets`), each item's folder renamed, else its files cloned
//! (reflinks), else copied, and the record follows when all are there.

use std::fs;
use std::io;
use std::path::Path;
use std::path::PathBuf;

use foxden_core::ItemId;
use foxden_core::ServerPaths;
use foxden_core::TrickplayStore;
use foxden_os::background;
use foxden_os::folder_move;
use foxden_os::folder_move::Transfer;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::AppState;
use crate::ConfigError;
use crate::ConfigStore;
use crate::library::media_folders;

/// The file naming the folder the sets are in.
const RECORD_FILE: &str = "trickplay-root";

/// Where trickplay sets are kept from this start: the configured folder
/// (made when missing), moving from the recorded one when they differ.
/// A configured folder that cannot be made is not used: the sets stay
/// where they are (the server says so once logging runs,
/// [`report_unused_setting`]).
///
/// # Errors
/// The configuration cannot be read.
pub fn resolve(paths: &ServerPaths) -> Result<TrickplayStore, ConfigError> {
    let config = ConfigStore::open(&paths.config_dir)?;
    let internal_data = paths.internal_data_dir();
    let default = TrickplayStore::default_root(&internal_data);
    let recorded = recorded_root(&internal_data).unwrap_or_else(|| default.clone());
    let configured = config.storage().trickplay_dir().unwrap_or(default);
    if configured == recorded {
        return Ok(TrickplayStore::in_folder(&configured));
    }
    if fs::create_dir_all(&configured).is_err() {
        return Ok(TrickplayStore::in_folder(&recorded));
    }
    if recorded.is_dir() {
        Ok(TrickplayStore::in_folder(&configured).moving_from(&recorded))
    } else {
        // Nothing to move: the new folder is the one from now on. Without
        // the record the next start finds nothing to move again and tries
        // anew, so a failure changes nothing.
        drop(record(&internal_data, &configured));
        Ok(TrickplayStore::in_folder(&configured))
    }
}

/// Logs that `TrickplayPath` names a folder this run does not use (it
/// could not be made).
pub fn report_unused_setting(config: &ConfigStore, paths: &ServerPaths) {
    if let Some(configured) = config.storage().trickplay_dir()
        && configured != paths.trickplay.root()
    {
        tracing::warn!(
            configured = %configured.display(),
            used = %paths.trickplay.root().display(),
            "TrickplayPath cannot be made; trickplay sets stay where they are"
        );
    }
}

/// The folder recorded in `internal_data`, if any.
fn recorded_root(internal_data: &Path) -> Option<PathBuf> {
    let text = fs::read_to_string(internal_data.join(RECORD_FILE)).ok()?;
    let path = PathBuf::from(text.trim());
    path.is_absolute().then_some(path)
}

fn record(internal_data: &Path, root: &Path) -> io::Result<()> {
    let text = root.to_str().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidData, "the folder's name is not UTF-8")
    })?;
    fs::create_dir_all(internal_data)?;
    fs::write(internal_data.join(RECORD_FILE), format!("{text}\n"))
}

/// How the sets reached the new folder.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct MoveCounts {
    renamed: usize,
    cloned: usize,
    copied: usize,
    /// Left in the old folder: the new one already had the item's sets.
    superseded: usize,
}

/// Moves every item's sets from the previous trickplay folder to the
/// current one (nothing without a move), an item at a time under the
/// trickplay turn, then records the current folder. Stops early at
/// `cancel`; the next start goes on. Nothing moves while either folder
/// overlaps a library folder, compared with links resolved: the move
/// deletes from the one and writes to the other (ADR 0070).
pub async fn move_sets(state: &AppState, cancel: &CancellationToken) {
    let store = &state.environment.paths.trickplay;
    let Some(previous) = store.previous() else {
        return;
    };
    let locations = match media_folders::locations(state).await {
        Ok(locations) => locations,
        Err(error) => {
            tracing::error!(
                ?error,
                "Cannot read the libraries; trickplay sets do not move"
            );
            return;
        }
    };
    for folder in [previous, store.root()] {
        if let Some(location) = media_folders::overlapping(folder, &locations) {
            tracing::error!(
                folder = %folder.display(),
                location,
                "A trickplay folder overlaps a library folder; trickplay sets do not move"
            );
            return;
        }
    }
    tracing::info!(
        from = %previous.display(),
        to = %store.root().display(),
        "Moving trickplay sets"
    );
    let mut counts = MoveCounts::default();
    for item in item_folders(previous).await {
        if cancel.is_cancelled() {
            return;
        }
        let _one_at_a_time = state.pictures.lock().await;
        let target = store.item_dir(item.id);
        let source = item.path.clone();
        let moved = background::spawn_blocking(move || move_item(&source, &target)).await;
        match moved {
            Ok(Ok(Some(transfer))) => match transfer {
                Transfer::Renamed => counts.renamed += 1,
                Transfer::Cloned => counts.cloned += 1,
                Transfer::Copied => counts.copied += 1,
            },
            Ok(Ok(None)) => counts.superseded += 1,
            Ok(Err(error)) => {
                tracing::error!(folder = %item.path.display(), %error, "Cannot move trickplay sets");
                return;
            }
            Err(error) => {
                tracing::error!(%error, "Moving trickplay sets failed");
                return;
            }
        }
    }
    remove_empty_folders(previous).await;
    if let Err(error) = record(&state.environment.paths.internal_data_dir(), store.root()) {
        tracing::error!(%error, "Cannot record the trickplay folder");
        return;
    }
    tracing::info!(
        renamed = counts.renamed,
        cloned = counts.cloned,
        copied = counts.copied,
        superseded = counts.superseded,
        "Trickplay sets moved"
    );
}

/// An item's folder in a trickplay folder.
struct ItemFolder {
    id: ItemId,
    path: PathBuf,
}

/// The item folders below `root` in its layout
/// (`<first two characters>/<id>`); anything else there is not ours and
/// stays.
async fn item_folders(root: &Path) -> Vec<ItemFolder> {
    let root = root.to_path_buf();
    background::spawn_blocking(move || {
        let mut found = Vec::new();
        let Ok(prefixes) = fs::read_dir(&root) else {
            return found;
        };
        for prefix in prefixes.flatten() {
            let Ok(items) = fs::read_dir(prefix.path()) else {
                continue;
            };
            for item in items.flatten() {
                let name = item.file_name();
                let Some(id) = name.to_str().and_then(|name| Uuid::parse_str(name).ok()) else {
                    continue;
                };
                let id = ItemId::from_uuid(id);
                // Exactly where the layout puts this id, and a folder.
                let is_ours = foxden_core::trickplay_item_dir(&root, id) == item.path()
                    && item.file_type().is_ok_and(|kind| kind.is_dir());
                if is_ours {
                    found.push(ItemFolder {
                        id,
                        path: item.path(),
                    });
                }
            }
        }
        found
    })
    .await
    .unwrap_or_default()
}

/// Moves one item's folder to `target`; when `target` already holds the
/// item's sets (made there since the setting changed), they win and the
/// old folder goes: `None`.
fn move_item(source: &Path, target: &Path) -> io::Result<Option<Transfer>> {
    if target.exists() {
        fs::remove_dir_all(source)?;
        return Ok(None);
    }
    folder_move::move_folder(source, target).map(Some)
}

/// Removes `root`'s emptied prefix folders and `root` itself when empty.
async fn remove_empty_folders(root: &Path) {
    let root = root.to_path_buf();
    let removed = background::spawn_blocking(move || {
        if let Ok(prefixes) = fs::read_dir(&root) {
            for prefix in prefixes.flatten() {
                // Only an empty folder goes.
                drop(fs::remove_dir(prefix.path()));
            }
        }
        drop(fs::remove_dir(&root));
    })
    .await;
    if let Err(error) = removed {
        tracing::warn!(%error, "Cannot tidy the old trickplay folder");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::StorageOptions;

    fn paths(dir: &Path) -> ServerPaths {
        ServerPaths::new(dir, None, None, None, Path::new("web"))
    }

    fn set_trickplay_path(paths: &ServerPaths, path: &Path) {
        let config = ConfigStore::open(&paths.config_dir).expect("config");
        config
            .save_storage(StorageOptions {
                trickplay_path: path.display().to_string(),
            })
            .expect("saved");
    }

    #[test]
    fn the_default_folder_needs_no_move() {
        let dir = tempfile::tempdir().expect("temp dir");
        let paths = paths(dir.path());
        paths.create_dirs().expect("folders");
        let store = resolve(&paths).expect("resolved");
        assert_eq!(store, paths.trickplay, "Jellyfin's place");
    }

    #[test]
    fn a_new_folder_moves_the_sets_once_they_exist() {
        let dir = tempfile::tempdir().expect("temp dir");
        let paths = paths(dir.path());
        paths.create_dirs().expect("folders");
        let new = dir.path().join("big-disk").join("trickplay");
        set_trickplay_path(&paths, &new);

        let store = resolve(&paths).expect("resolved");
        assert_eq!(store.root(), new, "nothing to move: used at once");
        assert_eq!(store.previous(), None, "no move");
        assert_eq!(
            recorded_root(&paths.internal_data_dir()),
            Some(new.clone()),
            "and recorded"
        );

        // Sets in the recorded folder move to a newly configured one.
        fs::create_dir_all(&new).expect("sets made there");
        let newer = dir.path().join("other").join("trickplay");
        set_trickplay_path(&paths, &newer);
        let store = resolve(&paths).expect("resolved");
        assert_eq!(store.root(), newer, "the new folder");
        assert_eq!(store.previous(), Some(new.as_path()), "moving from the old");
        assert!(newer.is_dir(), "made at start, before the lock");
    }

    #[test]
    fn an_unusable_folder_keeps_the_sets_where_they_are() {
        let dir = tempfile::tempdir().expect("temp dir");
        let paths = paths(dir.path());
        paths.create_dirs().expect("folders");
        let file = dir.path().join("a-file");
        fs::write(&file, "not a folder").expect("file");
        set_trickplay_path(&paths, &file.join("trickplay"));
        let store = resolve(&paths).expect("resolved");
        assert_eq!(store, paths.trickplay, "the recorded folder stays in use");
    }

    #[tokio::test]
    async fn items_move_and_sets_made_since_win() {
        let dir = tempfile::tempdir().expect("temp dir");
        let old = dir.path().join("old");
        let new = dir.path().join("new");
        let id = ItemId::from_uuid(Uuid::from_u128(0x4c1e_1b5c));
        let source = foxden_core::trickplay_item_dir(&old, id);
        fs::create_dir_all(source.join("320 - 10x10")).expect("set");
        fs::write(source.join("320 - 10x10").join("0.jpg"), "sheet").expect("sheet");
        fs::create_dir_all(old.join("zz").join("not-an-item")).expect("a stranger");
        let found = item_folders(&old).await;
        assert_eq!(found.len(), 1, "only the item's folder");
        assert_eq!(found[0].path, source, "found where the layout puts it");

        let target = foxden_core::trickplay_item_dir(&new, id);
        let moved = move_item(&source, &target).expect("moved");
        assert_eq!(moved, Some(Transfer::Renamed), "same file system");
        assert!(target.join("320 - 10x10").join("0.jpg").is_file(), "there");

        fs::create_dir_all(&source).expect("an old copy again");
        assert_eq!(
            move_item(&source, &target).expect("handled"),
            None,
            "the new folder's sets win"
        );
        assert!(!source.exists(), "the old copy goes");
    }
}
