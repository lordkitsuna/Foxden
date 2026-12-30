//! Shared helpers: the Jellyfin 10.11.11 fixture and the one from
//! Jellyfin's development line (`scripts/gen-jellyfin-fixture.py
//! [--unstable]`).

use std::fs;
use std::path::Path;
use std::path::PathBuf;

use foxden_core::ItemId;
use foxden_import::JellyfinImport;
use uuid::Uuid;

/// `testdata/jellyfin-10.11`.
pub fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/jellyfin-10.11")
}

/// `testdata/jellyfin-unstable`: the same library and steps in a build
/// of Jellyfin's development line.
pub fn unstable_fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/jellyfin-unstable")
}

/// The fixture's program data folder (the container's `/config`).
pub fn program_data() -> PathBuf {
    fixture().join("program-data")
}

/// A copy of the fixture's program data folder in `folder`, to alter.
pub fn copy_program_data(folder: &Path) -> PathBuf {
    let target = folder.join("program-data");
    copy_tree(&program_data(), &target);
    target
}

/// A copy of the fixture's media folder in `folder`, for tests that put
/// files beside the media; its path.
pub fn copy_media(folder: &Path) -> PathBuf {
    let target = folder.join("media");
    copy_tree(&fixture().join("media"), &target);
    target
}

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("create a folder");
    for entry in fs::read_dir(from).expect("read a folder") {
        let entry = entry.expect("an entry");
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), &target).expect("copy a file");
        }
    }
}

/// The id here of the item Jellyfin calls `jellyfin_id` (new when its
/// media folder moved, as in these tests).
pub fn ours(import: &JellyfinImport, jellyfin_id: Uuid) -> ItemId {
    import
        .item_id(ItemId::from_uuid(jellyfin_id))
        .expect("the item is imported")
}
