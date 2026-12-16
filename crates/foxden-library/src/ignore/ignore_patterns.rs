//! `is_ignored_path`: Jellyfin's built-in ignore globs
//! (`Emby.Server.Implementations/Library/IgnorePatterns.cs`, matched with
//! DotNet.Glob, case ignored).
//!
//! Every pattern starts with `**/`, which matches any prefix ending at a
//! `/`, or nothing; `*` and `?` stay inside one segment; a trailing `/**`
//! matches the rest of the path after a `/`, however long.

use crate::ignore::wildcard;

/// The patterns after their leading `**/`.
const PATTERNS: &[&str] = &[
    "small.jpg",
    "albumart.jpg",
    // .*/sample\..{1,5}
    "sample.?",
    "sample.??",
    "sample.???",
    "sample.????",
    "sample.?????",
    "*.sample.?",
    "*.sample.??",
    "*.sample.???",
    "*.sample.????",
    "*.sample.?????",
    "sample/*",
    // Directories
    "metadata/**",
    "metadata",
    "ps3_update/**",
    "ps3_update",
    "ps3_vprm/**",
    "ps3_vprm",
    "extrafanart/**",
    "extrafanart",
    "extrathumbs/**",
    "extrathumbs",
    ".actors/**",
    ".actors",
    ".wd_tv/**",
    ".wd_tv",
    "lost+found/**",
    "lost+found",
    "subs/**",
    "subs",
    ".snapshots/**",
    ".snapshots",
    ".snapshot/**",
    ".snapshot",
    // Trickplay files
    "*.trickplay",
    "*.trickplay/**",
    // WMC temp recording directories that will constantly be written to
    "TempRec/**",
    "TempRec",
    "TempSBE/**",
    "TempSBE",
    // Synology
    "eaDir/**",
    "eaDir",
    "@eaDir/**",
    "@eaDir",
    "#recycle/**",
    "#recycle",
    // Qnap
    "@Recycle/**",
    "@Recycle",
    ".@__thumb/**",
    ".@__thumb",
    "$RECYCLE.BIN/**",
    "$RECYCLE.BIN",
    "System Volume Information/**",
    "System Volume Information",
    ".grab/**",
    ".grab",
    // Unix hidden files
    ".*",
    "thumbs.db",
    // bts sync files
    "*.bts",
    "*.sync",
    // zfs
    ".zfs/**",
    ".zfs",
];

/// `IgnorePatterns.ShouldIgnore`: whether the full path matches one of
/// Jellyfin's built-in ignore patterns.
#[must_use]
pub fn is_ignored_path(path: &str) -> bool {
    let mut starts = vec![0];
    for (index, byte) in path.bytes().enumerate() {
        if byte == b'/' {
            starts.push(index + 1);
        }
    }
    starts.into_iter().any(|start| {
        PATTERNS
            .iter()
            .any(|pattern| matches_tail(pattern, &path[start..]))
    })
}

/// Whether `tail` (the path after the `**/` prefix) matches `pattern`.
fn matches_tail(pattern: &str, tail: &str) -> bool {
    let pattern_segments: Vec<&str> = pattern.split('/').collect();
    let tail_segments: Vec<&str> = tail.split('/').collect();
    let (fixed, open_end) = match pattern_segments.split_last() {
        Some((&"**", fixed)) => (fixed, true),
        _ => (pattern_segments.as_slice(), false),
    };
    let enough = if open_end {
        tail_segments.len() > fixed.len()
    } else {
        tail_segments.len() == fixed.len()
    };
    enough
        && fixed
            .iter()
            .zip(&tail_segments)
            .all(|(pattern, segment)| wildcard::matches(pattern, segment))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_trailing_double_star_needs_a_slash() {
        assert!(matches_tail("metadata/**", "metadata/"), "empty rest");
        assert!(matches_tail("metadata/**", "Metadata/a/b"), "any rest");
        assert!(
            !matches_tail("metadata/**", "metadata"),
            "the folder itself"
        );
        assert!(!matches_tail("sample/*", "sample/a/b"), "one segment");
    }
}
