//! Free and used space of a folder (Jellyfin's
//! `StorageHelper.GetFreeSpaceOf`, .NET's `DriveInfo` on Linux).

use crate::system::drive_type_table;
use std::path::Path;

use foxden_model::generated::objects::FolderStorageDto;

/// `GetFreeSpaceOf(path)`: `statfs` of the folder: free = block size ×
/// available blocks, used = total − free, the drive type from the file
/// system's magic number, and the path itself as the device id (.NET's
/// `DriveInfo.Name` on Unix). Any failure (e.g. a missing folder) gives
/// -1, -1 and no type or device, as Jellyfin's catch-all does.
#[must_use]
pub fn folder_storage(path: &Path) -> FolderStorageDto {
    let text = path.display().to_string();
    match rustix::fs::statfs(path) {
        Ok(stats) => {
            let block = u64::try_from(stats.f_bsize).unwrap_or_default();
            let free = block.saturating_mul(stats.f_bavail);
            let total = block.saturating_mul(stats.f_blocks);
            let magic = u64::try_from(stats.f_type).unwrap_or_default();
            FolderStorageDto {
                device_id: Some(text.clone()),
                free_space: i64::try_from(free).unwrap_or(i64::MAX),
                path: text,
                storage_type: Some(drive_type_table::drive_type(magic).to_owned()),
                used_space: i64::try_from(total.saturating_sub(free)).unwrap_or(i64::MAX),
            }
        }
        Err(_) => FolderStorageDto {
            device_id: None,
            free_space: -1,
            path: text,
            storage_type: None,
            used_space: -1,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn existing_and_missing_folders() {
        let dir = tempfile::tempdir().unwrap();
        let storage = folder_storage(dir.path());
        assert!(storage.free_space >= 0 && storage.used_space >= 0);
        assert_eq!(storage.device_id.as_deref(), Some(storage.path.as_str()));
        assert!(storage.storage_type.is_some());

        let missing = folder_storage(&dir.path().join("missing"));
        assert_eq!((missing.free_space, missing.used_space), (-1, -1));
        assert_eq!((missing.storage_type, missing.device_id), (None, None));
    }
}
