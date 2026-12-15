//! `ResolvedHomeVideos`: the folders and videos found in a home videos
//! library's folders, before they become items.

use std::path::PathBuf;

/// A folder holding videos somewhere below it (`Folder`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeVideoFolder {
    pub path: PathBuf,
    /// The folder name.
    pub name: String,
    /// The folder it is in, unless that is the media folder.
    pub parent: Option<PathBuf>,
}

/// A video file (`Video`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeVideo {
    pub path: PathBuf,
    /// The file name without its extension.
    pub name: String,
    /// The folder it is in, unless that is the media folder.
    pub parent: Option<PathBuf>,
    /// `<video stem>.nfo`.
    pub nfo: Option<PathBuf>,
}

/// A home videos media folder's contents, parents before children.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResolvedHomeVideos {
    pub folders: Vec<HomeVideoFolder>,
    pub videos: Vec<HomeVideo>,
}
