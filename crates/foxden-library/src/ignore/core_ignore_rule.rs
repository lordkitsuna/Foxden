//! `is_core_ignored`: Jellyfin's `CoreResolutionIgnoreRule` for entries
//! inside a library's media folders.
//!
//! Jellyfin also never ignores paths below its program data `root` folder
//! (its libraries' own directories); ours are rows (ADR 0014), so media
//! folders never lie there and the exception is left out.

use foxden_naming::extensions;
use foxden_naming::extras;

use crate::ignore::ignore_patterns;

/// The item an entry would be a child of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParentKind {
    /// The library itself: the entry is directly in one of its media
    /// folders (Jellyfin's `IsTopParent`).
    Library,
    /// Any folder below that.
    Folder,
}

/// `BaseItem.ThemeSongFileName`.
const THEME_SONG_STEM: &str = "theme";

/// Whether the entry at `path` (its full path, `/`-separated) is skipped:
/// it matches a built-in ignore pattern; or it is an extras folder below
/// the library's top level; or it is a `theme.<audio>` file (the stem
/// compared ordinally, as Jellyfin does: `Theme.mp3` is a track, though
/// it is a theme song extra in a movie or series folder).
#[must_use]
pub fn is_core_ignored(path: &str, is_directory: bool, parent: ParentKind) -> bool {
    if ignore_patterns::is_ignored_path(path) {
        return true;
    }
    let name = path.rsplit('/').next().unwrap_or(path);
    if is_directory {
        return parent == ParentKind::Folder && extras::folder_extra_type(name).is_some();
    }
    extensions::stem(name) == THEME_SONG_STEM && extensions::is_audio(name)
}
