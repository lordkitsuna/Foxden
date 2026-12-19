//! Moving a folder of the server's own files to another place as cheaply
//! as the file systems allow: a rename on the same file system (nothing
//! is written), else each file cloned (`FICLONE`: a reflink, sharing the
//! data, on btrfs, XFS and others that support it across their mounts),
//! else copied. Blocking: run it on a blocking thread.

use std::fs;
use std::io;
use std::path::Path;
use std::path::PathBuf;

/// How a folder or file reached its new place, the cheapest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Transfer {
    /// Renamed: nothing written.
    Renamed,
    /// Every file cloned: the data shared, not written again.
    Cloned,
    /// At least one file's data written again.
    Copied,
}

/// Moves the folder `from` to `to`, which must not exist (its parent is
/// made). Across file systems the files reach `<to>.partial` first and
/// it is renamed into place, so a failure leaves no half folder at `to`;
/// `from` is removed only after that.
///
/// # Errors
/// `to` exists, or a folder or file cannot be read, written or removed.
pub fn move_folder(from: &Path, to: &Path) -> io::Result<Transfer> {
    if to.exists() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("{} exists", to.display()),
        ));
    }
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent)?;
    }
    if fs::rename(from, to).is_ok() {
        return Ok(Transfer::Renamed);
    }
    let mut staging = to.as_os_str().to_owned();
    staging.push(".partial");
    let staging = PathBuf::from(staging);
    if staging.exists() {
        fs::remove_dir_all(&staging)?;
    }
    let transfer = copy_tree(from, &staging)?;
    fs::rename(&staging, to)?;
    fs::remove_dir_all(from)?;
    Ok(transfer)
}

/// Copies the folder `from` to `to` (made), its files cloned where the
/// file system can; links and other special files are left out.
fn copy_tree(from: &Path, to: &Path) -> io::Result<Transfer> {
    let mut transfer = Transfer::Cloned;
    let mut pending = vec![(from.to_path_buf(), to.to_path_buf())];
    while let Some((source, target)) = pending.pop() {
        fs::create_dir(&target)?;
        for entry in fs::read_dir(&source)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            let destination = target.join(entry.file_name());
            if kind.is_dir() {
                pending.push((entry.path(), destination));
            } else if kind.is_file() {
                transfer = transfer.max(clone_file(&entry.path(), &destination)?);
            }
        }
    }
    Ok(transfer)
}

/// Makes `to` a copy of the file `from`: a clone where the file system
/// can, else a copy (`std::fs::copy`, which the kernel may still speed
/// up with `copy_file_range`).
///
/// # Errors
/// `from` cannot be read or `to` written.
pub fn clone_file(from: &Path, to: &Path) -> io::Result<Transfer> {
    #[cfg(target_os = "linux")]
    {
        let source = fs::File::open(from)?;
        let target = fs::File::create(to)?;
        if rustix::fs::ioctl_ficlone(&target, &source).is_ok() {
            return Ok(Transfer::Cloned);
        }
    }
    fs::copy(from, to)?;
    Ok(Transfer::Copied)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder_with_sets(root: &Path) {
        let set = root.join("320 - 10x10");
        fs::create_dir_all(&set).expect("set folder");
        fs::write(set.join("0.jpg"), "sheet 0").expect("sheet");
        fs::write(set.join("1.jpg"), "sheet 1").expect("sheet");
    }

    fn sheets(root: &Path) -> Vec<String> {
        let set = root.join("320 - 10x10");
        ["0.jpg", "1.jpg"]
            .iter()
            .map(|name| fs::read_to_string(set.join(name)).expect("sheet"))
            .collect()
    }

    #[test]
    fn a_folder_on_the_same_file_system_is_renamed() {
        let dir = tempfile::tempdir().expect("temp dir");
        let from = dir.path().join("old").join("ab").join("item");
        folder_with_sets(&from);
        let to = dir.path().join("new").join("ab").join("item");
        let transfer = move_folder(&from, &to).expect("moved");
        assert_eq!(transfer, Transfer::Renamed, "same file system");
        assert_eq!(sheets(&to), ["sheet 0", "sheet 1"], "the sheets moved");
        assert!(!from.exists(), "nothing left behind");
    }

    #[test]
    fn copies_keep_the_tree_and_its_contents() {
        let dir = tempfile::tempdir().expect("temp dir");
        let from = dir.path().join("item");
        folder_with_sets(&from);
        let to = dir.path().join("copy");
        let transfer = copy_tree(&from, &to).expect("copied");
        assert!(
            transfer != Transfer::Renamed,
            "a copy is cloned or copied: {transfer:?}"
        );
        assert_eq!(sheets(&to), ["sheet 0", "sheet 1"], "the same sheets");
        assert!(from.exists(), "a copy leaves the source");
    }

    #[test]
    fn an_existing_target_is_refused() {
        let dir = tempfile::tempdir().expect("temp dir");
        let from = dir.path().join("item");
        folder_with_sets(&from);
        let to = dir.path().join("taken");
        fs::create_dir(&to).expect("target");
        let error = move_folder(&from, &to).expect_err("refused");
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{error}");
        assert!(from.exists(), "the source stays");
    }
}
