//! A local file as an ffmpeg input: `file:<path>`, as the transcode
//! command lines give theirs, so a relative name that looks like a
//! protocol (`concat:`, `subfile,,`, `http:`) is read as the file it is.

use std::ffi::OsString;
use std::path::Path;

/// `file:<path>`, for `-i`.
#[must_use]
pub fn local_file(path: &Path) -> OsString {
    let mut input = OsString::from("file:");
    input.push(path);
    input
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    #[test]
    fn files_are_named_by_the_file_protocol() {
        assert_eq!(
            super::local_file(Path::new("/media/Show/a.mkv")),
            "file:/media/Show/a.mkv"
        );
        assert_eq!(
            super::local_file(Path::new("concat:a.mkv|b.mkv")),
            "file:concat:a.mkv|b.mkv"
        );
    }
}
