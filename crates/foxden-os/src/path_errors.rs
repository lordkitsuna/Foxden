//! What a failed path lookup means, where the portable `io::ErrorKind`
//! does not say (`FilesystemLoop` is not stable).

use std::io;

/// The lookup followed links that loop, or too many of them (`ELOOP`):
/// the path leads nowhere, like a broken link.
#[must_use]
pub fn is_link_loop(error: &io::Error) -> bool {
    error.raw_os_error() == Some(rustix::io::Errno::LOOP.raw_os_error())
}

#[cfg(test)]
mod tests {
    use std::io;

    #[test]
    fn a_loop_of_links_is_told_apart() {
        let folder = std::env::temp_dir().join(format!("foxden-loop-{}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("folder");
        let link = folder.join("a");
        drop(std::fs::remove_file(&link));
        std::os::unix::fs::symlink(&link, &link).expect("link to itself");
        let error = std::fs::metadata(&link).expect_err("loops");
        assert!(super::is_link_loop(&error), "{error}");
        assert!(
            !super::is_link_loop(&io::Error::from(io::ErrorKind::NotFound)),
            "not found"
        );
        std::fs::remove_dir_all(&folder).expect("clean up");
    }
}
