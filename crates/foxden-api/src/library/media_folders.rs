//! The library folders: they belong to the *arr manager, and the server
//! never writes into them (ADR 0018, ADR 0023, ADR 0070). Settings and
//! checks that name a folder to write to ask here first.

use std::fs;
use std::path::Path;
use std::path::PathBuf;

use crate::ApiError;
use crate::AppState;

/// Every library's folders.
///
/// # Errors
/// The libraries cannot be read.
pub async fn locations(state: &AppState) -> Result<Vec<String>, ApiError> {
    let mut locations = Vec::new();
    for library in state.database.libraries().all().await? {
        locations.extend(library.locations().into_iter().map(str::to_owned));
    }
    Ok(locations)
}

/// The library folder in `locations` that `folder` is, or is inside.
#[must_use]
pub fn holding<'a>(folder: &Path, locations: &'a [String]) -> Option<&'a str> {
    let folders = forms(folder);
    locations.iter().map(String::as_str).find(|location| {
        let media = forms(Path::new(location));
        folders
            .iter()
            .any(|folder| media.iter().any(|media| folder.starts_with(media)))
    })
}

/// The library folder in `locations` that `folder` is, is inside or
/// holds.
#[must_use]
pub fn overlapping<'a>(folder: &Path, locations: &'a [String]) -> Option<&'a str> {
    let folders = forms(folder);
    locations.iter().map(String::as_str).find(|location| {
        let media = forms(Path::new(location));
        folders.iter().any(|folder| {
            media
                .iter()
                .any(|media| folder.starts_with(media) || media.starts_with(folder))
        })
    })
}

/// `path` as given and, when it exists, with `..` and links resolved
/// (a link or `..` would otherwise lead into a library unseen).
fn forms(path: &Path) -> Vec<PathBuf> {
    let mut forms = vec![path.to_path_buf()];
    if let Ok(resolved) = fs::canonicalize(path)
        && resolved != path
    {
        forms.push(resolved);
    }
    forms
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn folders_in_the_media_are_found_through_links_and_dots() {
        let root = tempfile::tempdir().expect("temp dir");
        let media = root.path().join("media");
        let season = media.join("Show").join("Season 1");
        fs::create_dir_all(&season).expect("folders");
        let elsewhere = root.path().join("elsewhere");
        fs::create_dir(&elsewhere).expect("a folder");
        let link = root.path().join("link");
        std::os::unix::fs::symlink(&season, &link).expect("a link");
        let locations = vec![media.to_string_lossy().into_owned()];
        let found = |folder: &Path| holding(folder, &locations).is_some();
        assert!(found(&media), "the library folder itself");
        assert!(found(&season), "a folder inside it");
        assert!(found(&link), "a link into it");
        assert!(found(&elsewhere.join("..").join("media")), "dots");
        assert!(!found(&elsewhere), "a folder of its own");
        assert!(!found(root.path()), "a folder holding it");
        assert!(
            overlapping(root.path(), &locations).is_some(),
            "a folder holding it overlaps"
        );
        assert!(overlapping(&elsewhere, &locations).is_none());
    }
}
