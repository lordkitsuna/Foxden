//! `is_disc_folder`: an album's disc folder (`CD1`, `Disc 02 (Title)`),
//! Jellyfin's `AlbumParser.IsMultiPart`; `disc_folder_number`, its
//! number (ours, P23.8q).

use std::sync::LazyLock;

use regex::Regex;

/// `AlbumParser.CleanRegex`.
static SEPARATORS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[-.()\s]+").expect("built-in pattern compiles"));

/// `NamingOptions.AlbumStackingPrefixes`, in Jellyfin's order.
const PREFIXES: &[&str] = &[
    "cd",
    "digital media",
    "disc",
    "disk",
    "vol",
    "volume",
    "part",
    "act",
];

/// Whether the last component of `path` names a disc of a multi-disc
/// album: a stacking prefix (case ignored) followed by a number, after
/// `-`, `.`, `(`, `)` and white space runs became single spaces.
#[must_use]
pub fn is_disc_folder(path: &str) -> bool {
    disc_folder_number(path).is_some()
}

/// The number of the disc folder `path` names (`Disc 02 (Title)`: 2), as
/// [`is_disc_folder`] reads it.
#[must_use]
pub fn disc_folder_number(path: &str) -> Option<i32> {
    let name = path.rsplit('/').next().unwrap_or(path);
    let cleaned = SEPARATORS.replace_all(name, " ");
    let trimmed = cleaned.trim_start();
    for prefix in PREFIXES {
        let Some(head) = trimmed.get(..prefix.len()) else {
            continue;
        };
        if !head.eq_ignore_ascii_case(prefix) {
            continue;
        }
        let rest = trimmed[prefix.len()..].trim();
        let first = rest.split(' ').next().unwrap_or_default();
        if let Ok(number) = first.parse::<i32>() {
            return Some(number);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `MultiDiscAlbumTests.AlbumParser_MultidiscPath_Identifies`.
    #[test]
    fn album_parser_multidisc_path_identifies() {
        let cases = [
            ("", false),
            ("C:/", false),
            ("/home/", false),
            ("blah blah", false),
            ("D:/music/weezer/03 Pinkerton", false),
            ("D:/music/michael jackson/Bad (2012 Remaster)", false),
            ("cd1", true),
            ("disc18", true),
            ("disk10", true),
            ("vol7", true),
            ("volume1", true),
            ("cd 1", true),
            ("disc 1", true),
            ("disk 1", true),
            ("disk", false),
            ("disk ·", false),
            ("disk a", false),
            ("disk volume", false),
            ("disc disc", false),
            ("disk disc 6", false),
            ("cd  - 1", true),
            ("disc- 1", true),
            ("disk - 1", true),
            ("Disc 01 (Hugo Wolf · 24 Lieder)", true),
            ("Disc 04 (Encores and Folk Songs)", true),
            ("Disc04 (Encores and Folk Songs)", true),
            ("Disc 04(Encores and Folk Songs)", true),
            ("Disc04(Encores and Folk Songs)", true),
            (
                "D:/Video/MBTestLibrary/VideoTest/music/.38 special/anth/Disc 2",
                true,
            ),
            (
                "[1985] Opportunities (Let's make lots of money) (1985)",
                false,
            ),
            ("Blah 04(Encores and Folk Songs)", false),
        ];
        for (path, expected) in cases {
            assert_eq!(is_disc_folder(path), expected, "{path:?}");
        }
    }

    #[test]
    fn disc_folders_give_their_number() {
        assert_eq!(disc_folder_number("/music/Album/Disc 2"), Some(2));
        assert_eq!(disc_folder_number("CD01"), Some(1));
        assert_eq!(disc_folder_number("Disk 3 (Bonus)"), Some(3));
        assert_eq!(disc_folder_number("/music/Album"), None);
    }
}
