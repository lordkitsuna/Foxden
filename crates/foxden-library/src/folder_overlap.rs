//! Whether two folders overlap, compared as given and with links and `..`
//! resolved, so that a link cannot lead a folder the server writes to
//! into a library folder unseen, or a library folder into the server's
//! own (ADR 0070). Used wherever a setting or a library names a folder.

use std::fs;
use std::path::Path;
use std::path::PathBuf;

/// Whether `inner` is `outer` or inside it, as given or with links and
/// `..` resolved ([`resolved`]).
#[must_use]
pub fn is_within(inner: &Path, outer: &Path) -> bool {
    let inners = forms(inner);
    let outers = forms(outer);
    inners
        .iter()
        .any(|inner| outers.iter().any(|outer| inner.starts_with(outer)))
}

/// Whether one of `first` and `second` is the other or inside it, as
/// given or resolved.
#[must_use]
pub fn overlaps(first: &Path, second: &Path) -> bool {
    is_within(first, second) || is_within(second, first)
}

/// `path` with links and `..` resolved in the part of it that exists:
/// its nearest existing ancestor resolved, the rest appended. A folder
/// not made yet below a link into a library is found in the library.
#[must_use]
pub fn resolved(path: &Path) -> PathBuf {
    let mut existing = path;
    let mut rest = Vec::new();
    loop {
        if let Ok(found) = fs::canonicalize(existing) {
            let mut resolved = found;
            for part in rest.iter().rev() {
                resolved.push(part);
            }
            return resolved;
        }
        match (existing.parent(), existing.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name);
                existing = parent;
            }
            // Nothing of it exists (or it ends in `..`): as given.
            _ => return path.to_path_buf(),
        }
    }
}

/// `path` as given and resolved, when that differs.
fn forms(path: &Path) -> Vec<PathBuf> {
    let mut forms = vec![path.to_path_buf()];
    let resolved = resolved(path);
    if resolved != path {
        forms.push(resolved);
    }
    forms
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_resolve_as_far_as_they_exist() {
        let root = tempfile::tempdir().expect("temp dir");
        let base = fs::canonicalize(root.path()).expect("resolves");
        assert_eq!(
            resolved(&root.path().join("a").join("b")),
            base.join("a").join("b"),
            "the missing part appended"
        );
        assert_eq!(
            resolved(Path::new("/no-such-folder-here/x")),
            Path::new("/no-such-folder-here/x"),
            "below the root, kept as it is"
        );
    }

    #[cfg(unix)]
    #[test]
    fn links_are_followed_where_they_exist() {
        let root = tempfile::tempdir().expect("temp dir");
        let media = root.path().join("media");
        fs::create_dir_all(media.join("Show")).expect("folders");
        let link = root.path().join("link");
        std::os::unix::fs::symlink(media.join("Show"), &link).expect("a link");
        assert!(is_within(&link, &media), "a link into it");
        assert!(
            is_within(&link.join("not-made-yet").join("x"), &media),
            "a folder not made yet below the link"
        );
        assert!(overlaps(root.path(), &link), "a folder holding it");
        assert!(
            !overlaps(&root.path().join("elsewhere"), &media),
            "a folder of its own"
        );
    }
}
