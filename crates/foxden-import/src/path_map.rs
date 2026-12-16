//! `PathMap`: paths as the old Jellyfin installation stored them,
//! rewritten for this host.
//!
//! Jellyfin stores some paths with virtual prefixes (`%AppDataPath%`,
//! `%MetadataPath%`, replaced case-insensitively) and the rest as it saw
//! them, which may differ from where the folders are now (a container's
//! `/config`, a moved media disk, a Windows drive).

use std::cmp::Reverse;
use std::path::Path;
use std::path::PathBuf;
use std::str::FromStr;

use crate::import_error::ImportError;

/// Jellyfin's virtual prefix for its data folder (`<program data>/data`).
pub const APP_DATA_PATH: &str = "%AppDataPath%";
/// Jellyfin's virtual prefix for its metadata folder.
pub const METADATA_PATH: &str = "%MetadataPath%";

/// `old=new`: a folder as the old installation saw it and where it is
/// now (the `--map` argument).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathMapping {
    /// The folder as the old installation stored it.
    pub from: String,
    /// Where it is on this host.
    pub to: PathBuf,
}

impl FromStr for PathMapping {
    type Err = ImportError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        match text.split_once('=') {
            Some((from, to)) if !from.is_empty() && !to.is_empty() => Ok(Self {
                from: from.to_owned(),
                to: PathBuf::from(to),
            }),
            _ => Err(ImportError::InvalidArgument(format!(
                "a path mapping is old=new, not {text:?}"
            ))),
        }
    }
}

/// How a prefix is compared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PrefixCase {
    Exact,
    /// Jellyfin's virtual prefixes, and Windows paths.
    IgnoreAscii,
}

#[derive(Debug, Clone)]
struct Prefix {
    from: String,
    to: PathBuf,
    case: PrefixCase,
}

/// Rewrites stored paths by their longest matching prefix.
#[derive(Debug, Clone, Default)]
pub struct PathMap {
    prefixes: Vec<Prefix>,
}

impl PathMap {
    /// A map that leaves every path as it is.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Maps `from` (a folder as the old installation saw it) to `to`.
    pub fn add(&mut self, from: &str, to: &Path) {
        let from = from.trim_end_matches(['/', '\\']);
        let case = if is_windows_path(from) {
            PrefixCase::IgnoreAscii
        } else {
            PrefixCase::Exact
        };
        self.insert(from, to, case);
    }

    /// Maps Jellyfin's virtual prefix `name` (such as [`APP_DATA_PATH`]).
    pub fn add_virtual(&mut self, name: &str, to: &Path) {
        self.insert(name, to, PrefixCase::IgnoreAscii);
    }

    fn insert(&mut self, from: &str, to: &Path, case: PrefixCase) {
        self.prefixes.retain(|prefix| prefix.from != from);
        self.prefixes.push(Prefix {
            from: from.to_owned(),
            to: to.to_owned(),
            case,
        });
        self.prefixes
            .sort_by_key(|prefix| Reverse(prefix.from.len()));
    }

    /// `stored` on this host: its longest mapped prefix replaced (a
    /// Windows remainder with `/` separators), or unchanged.
    #[must_use]
    pub fn map(&self, stored: &str) -> PathBuf {
        for prefix in &self.prefixes {
            let Some(rest) = strip_prefix(stored, prefix) else {
                continue;
            };
            let rest = rest.trim_start_matches(['/', '\\']);
            if rest.is_empty() {
                return prefix.to.clone();
            }
            let rest = if rest.contains('\\') && !rest.contains('/') {
                rest.replace('\\', "/")
            } else {
                rest.to_owned()
            };
            return prefix.to.join(rest);
        }
        PathBuf::from(stored)
    }
}

/// What follows `prefix` in `stored`, when `stored` is the prefix itself
/// or a path below it.
fn strip_prefix<'path>(stored: &'path str, prefix: &Prefix) -> Option<&'path str> {
    let head = stored.get(..prefix.from.len())?;
    let matches = match prefix.case {
        PrefixCase::Exact => head == prefix.from,
        PrefixCase::IgnoreAscii => head.eq_ignore_ascii_case(&prefix.from),
    };
    let rest = &stored[prefix.from.len()..];
    let at_boundary =
        rest.is_empty() || rest.starts_with(['/', '\\']) || prefix.from.ends_with('%');
    (matches && at_boundary).then_some(rest)
}

/// `C:\...` or `\\server\...`.
fn is_windows_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    path.starts_with("\\\\")
        || (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map() -> PathMap {
        let mut map = PathMap::new();
        map.add("/config", Path::new("/srv/old-jellyfin"));
        map.add("/media", Path::new("/mnt/media"));
        map.add("/media/movies", Path::new("/mnt/films"));
        map.add_virtual(APP_DATA_PATH, Path::new("/srv/old-jellyfin/data"));
        map.add("D:\\Media\\", Path::new("/mnt/windows"));
        map
    }

    #[test]
    fn the_longest_prefix_wins() {
        let map = map();
        assert_eq!(
            map.map("/media/movies/Heat.mkv"),
            Path::new("/mnt/films/Heat.mkv")
        );
        assert_eq!(
            map.map("/media/shows/a.mkv"),
            Path::new("/mnt/media/shows/a.mkv")
        );
        assert_eq!(map.map("/config/root"), Path::new("/srv/old-jellyfin/root"));
        assert_eq!(map.map("/media"), Path::new("/mnt/media"));
    }

    #[test]
    fn prefixes_end_at_a_separator() {
        assert_eq!(map().map("/mediaserver/a"), Path::new("/mediaserver/a"));
    }

    #[test]
    fn virtual_prefixes_ignore_case() {
        assert_eq!(
            map().map("%appdatapath%/playlists"),
            Path::new("/srv/old-jellyfin/data/playlists")
        );
    }

    #[test]
    fn windows_paths_ignore_case_and_take_slashes() {
        assert_eq!(
            map().map("d:\\media\\Movies\\Heat (1995)\\Heat.mkv"),
            Path::new("/mnt/windows/Movies/Heat (1995)/Heat.mkv")
        );
    }

    #[test]
    fn mappings_parse_from_arguments() {
        let mapping: PathMapping = "/media=/mnt/media".parse().expect("a mapping");
        assert_eq!(mapping.from, "/media");
        assert_eq!(mapping.to, Path::new("/mnt/media"));
        assert!("/media".parse::<PathMapping>().is_err(), "no =");
        assert!("=/mnt".parse::<PathMapping>().is_err(), "no old path");
    }
}
