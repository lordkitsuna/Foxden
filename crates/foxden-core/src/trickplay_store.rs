//! `TrickplayStore`: the server's own folder for trickplay sets (ADR 0071),
//! `<data>/trickplay` unless `TrickplayPath` names another, with Jellyfin's
//! layout below it: `<first two characters of the id>/<id>` (ids in
//! Jellyfin's `D` format). After `TrickplayPath` changes, the sets move
//! from the previous folder in the background; until then a set may still
//! be found there.

use std::path::Path;
use std::path::PathBuf;

use crate::ItemId;
use crate::TrickplayLocation;

/// Where the server keeps trickplay sets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrickplayStore {
    root: PathBuf,
    previous: Option<PathBuf>,
}

impl TrickplayStore {
    /// Sets kept in `root`.
    #[must_use]
    pub fn in_folder(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
            previous: None,
        }
    }

    /// Jellyfin's place: `trickplay` in the internal data folder (Jellyfin's
    /// `DataPath`, `ServerPaths::internal_data_dir`).
    #[must_use]
    pub fn default_root(internal_data_dir: &Path) -> PathBuf {
        internal_data_dir.join("trickplay")
    }

    /// This store while its sets move here from `previous` (no move when
    /// it is the same folder).
    #[must_use]
    pub fn moving_from(mut self, previous: &Path) -> Self {
        self.previous = (previous != self.root).then(|| previous.to_path_buf());
        self
    }

    /// The folder sets are made in.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The folder sets are moving from, if they are.
    #[must_use]
    pub fn previous(&self) -> Option<&Path> {
        self.previous.as_deref()
    }

    /// `item_id`'s folder, where its sets are made.
    #[must_use]
    pub fn item_dir(&self, item_id: ItemId) -> PathBuf {
        trickplay_item_dir(&self.root, item_id)
    }

    /// `item_id`'s folder holding its sets: the root's, unless only the
    /// previous folder has one yet.
    #[must_use]
    pub fn found_item_dir(&self, item_id: ItemId) -> PathBuf {
        let current = self.item_dir(item_id);
        match &self.previous {
            Some(previous) if !current.exists() => {
                let old = trickplay_item_dir(previous, item_id);
                if old.exists() { old } else { current }
            }
            _ => current,
        }
    }

    /// Every folder `item_id`'s sets may be in here (to remove them).
    #[must_use]
    pub fn item_dirs(&self, item_id: ItemId) -> Vec<PathBuf> {
        let mut dirs = vec![self.item_dir(item_id)];
        if let Some(previous) = &self.previous {
            dirs.push(trickplay_item_dir(previous, item_id));
        }
        dirs
    }

    /// Where `item_id`'s sets are made (`PathManager.GetTrickplayDirectory`):
    /// beside the media as `<file name>.trickplay` when the library keeps
    /// them there, else in this store.
    #[must_use]
    pub fn folder(
        &self,
        item_id: ItemId,
        media_path: &Path,
        location: TrickplayLocation,
    ) -> PathBuf {
        match location {
            TrickplayLocation::WithMedia => media_path.with_extension("trickplay"),
            TrickplayLocation::DataFolder => self.item_dir(item_id),
        }
    }

    /// Like [`Self::folder`], for reading: a set not yet moved here is
    /// found in the previous folder.
    #[must_use]
    pub fn found_folder(
        &self,
        item_id: ItemId,
        media_path: &Path,
        location: TrickplayLocation,
    ) -> PathBuf {
        match location {
            TrickplayLocation::WithMedia => media_path.with_extension("trickplay"),
            TrickplayLocation::DataFolder => self.found_item_dir(item_id),
        }
    }
}

/// `item_id`'s folder below a trickplay folder `root` (ours or Jellyfin's
/// `<DataPath>/trickplay`): `<first two characters of the id>/<id>`.
#[must_use]
pub fn trickplay_item_dir(root: &Path, item_id: ItemId) -> PathBuf {
    let id = item_id.as_uuid().hyphenated().to_string();
    root.join(&id[..2]).join(id)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use uuid::Uuid;

    use super::*;

    fn heat() -> ItemId {
        ItemId::from_uuid(Uuid::parse_str("4c1e1b5c3f2d4a6b8e9f0a1b2c3d4e5f").expect("an id"))
    }

    #[test]
    fn folders_follow_jellyfin() {
        let store =
            TrickplayStore::in_folder(&TrickplayStore::default_root(Path::new("/srv/jf/data")));
        assert_eq!(
            store.folder(
                heat(),
                Path::new("/m/Heat (1995).mkv"),
                TrickplayLocation::DataFolder
            ),
            Path::new("/srv/jf/data/trickplay/4c/4c1e1b5c-3f2d-4a6b-8e9f-0a1b2c3d4e5f")
        );
        assert_eq!(
            store.folder(
                heat(),
                Path::new("/m/Heat (1995).mkv"),
                TrickplayLocation::WithMedia
            ),
            Path::new("/m/Heat (1995).trickplay")
        );
    }

    #[test]
    fn a_set_not_yet_moved_is_found_in_the_previous_folder() {
        let dir = tempfile::tempdir().expect("temp dir");
        let old = dir.path().join("old");
        let new = dir.path().join("new");
        let store = TrickplayStore::in_folder(&new).moving_from(&old);
        assert_eq!(store.previous(), Some(old.as_path()), "moving");
        assert_eq!(
            store.found_item_dir(heat()),
            store.item_dir(heat()),
            "nowhere yet: made in the new folder"
        );
        fs::create_dir_all(trickplay_item_dir(&old, heat())).expect("old set");
        assert_eq!(
            store.found_item_dir(heat()),
            trickplay_item_dir(&old, heat()),
            "found where it was"
        );
        fs::create_dir_all(store.item_dir(heat())).expect("new set");
        assert_eq!(
            store.found_item_dir(heat()),
            store.item_dir(heat()),
            "the new folder wins once it has the set"
        );
        assert_eq!(store.item_dirs(heat()).len(), 2, "both are pruned");
    }

    #[test]
    fn the_same_folder_is_no_move() {
        let store = TrickplayStore::in_folder(Path::new("/t")).moving_from(Path::new("/t"));
        assert_eq!(store.previous(), None, "nothing to move");
    }
}
