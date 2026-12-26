//! `is_ignored_path`: Jellyfin's built-in ignore globs
//! (`Emby.Server.Implementations/Library/IgnorePatterns.cs`, matched with
//! DotNet.Glob, case ignored).
//!
//! Every pattern starts with `**/`, which matches any prefix ending at a
//! `/`, or nothing; `*` and `?` stay inside one segment; a trailing `/**`
//! matches the rest of the path after a `/`, however long.

use std::sync::LazyLock;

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
    let mut segments = Vec::new();
    for segment in path.split('/') {
        segments.push(wildcard::lowercase(segment));
    }
    PARSED.iter().any(|pattern| pattern.matches(&segments))
}

/// A pattern after its `**/`, split and lowercased once.
struct Pattern {
    /// The segments to match, in order, lowercased.
    fixed: Vec<Vec<char>>,
    /// A trailing `/**`: at least one more segment follows them.
    open_end: bool,
}

/// [`PATTERNS`], parsed at first use.
static PARSED: LazyLock<Vec<Pattern>> = LazyLock::new(|| {
    let mut parsed = Vec::with_capacity(PATTERNS.len());
    for pattern in PATTERNS {
        parsed.push(Pattern::parse(pattern));
    }
    parsed
});

impl Pattern {
    fn parse(pattern: &str) -> Self {
        let mut segments: Vec<&str> = pattern.split('/').collect();
        let open_end = segments.last() == Some(&"**");
        if open_end {
            segments.pop();
        }
        let mut fixed = Vec::with_capacity(segments.len());
        for segment in segments {
            fixed.push(wildcard::lowercase(segment));
        }
        Self { fixed, open_end }
    }

    /// Whether the path split into `segments` (lowercased) matches `**/`
    /// and the pattern: a pattern of fixed length can only match the last
    /// segments, an open-ended one any run of segments with another after
    /// it.
    fn matches(&self, segments: &[Vec<char>]) -> bool {
        let count = self.fixed.len();
        if self.open_end {
            segments.len() > count
                && (0..segments.len() - count)
                    .any(|start| self.matches_at(&segments[start..start + count]))
        } else {
            segments.len() >= count && self.matches_at(&segments[segments.len() - count..])
        }
    }

    /// Whether each fixed segment matches its counterpart in `segments`.
    fn matches_at(&self, segments: &[Vec<char>]) -> bool {
        self.fixed
            .iter()
            .zip(segments)
            .all(|(pattern, segment)| wildcard::matches_lowercase(pattern, segment))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The matching before the patterns were parsed once: every pattern
    /// against the path after every `/`.
    fn tried_at_every_start(path: &str) -> bool {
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

    fn lowered(path: &str) -> Vec<Vec<char>> {
        let mut segments = Vec::new();
        for segment in path.split('/') {
            segments.push(wildcard::lowercase(segment));
        }
        segments
    }

    #[test]
    fn a_trailing_double_star_needs_a_slash() {
        let metadata = Pattern::parse("metadata/**");
        assert!(metadata.matches(&lowered("metadata/")), "empty rest");
        assert!(metadata.matches(&lowered("Metadata/a/b")), "any rest");
        assert!(!metadata.matches(&lowered("metadata")), "the folder itself");
        assert!(
            !Pattern::parse("sample/*").matches(&lowered("sample/a/b")),
            "one segment"
        );
    }

    #[test]
    fn parsing_once_matches_as_trying_every_start_did() {
        let paths = [
            "",
            "/",
            "//",
            "metadata",
            "/media/Metadata/",
            "/media/metadata/x/y.jpg",
            "/media/show/metadata",
            "/media/movie/Sample.MKV",
            "/media/movie/sample.webm",
            "/media/movie/sample.mkv/inner",
            "/media/movie/the.sample.mp4",
            "/media/sample/a",
            "/media/sample/a/b",
            "/media/x/sample/",
            "/media/movies/#Recycle",
            "/media/movies/#recycle/a/b/c",
            "/media/Show.trickplay/320 - 10x10/0.jpg",
            "/media/Show.trickplay",
            "/media/.hidden/file.mkv",
            "/media/dir/.file",
            "/media/dir/Thumbs.DB",
            "/media/System Volume Information/x",
            "/media/\u{130}stanbul/METADATA/a",
            "/media/a.bts",
            "/media/a.sync/b",
            "small.jpg",
            "/a/albumart.jpg/b",
            "/movies/.zfs",
            "/movies/.zfs/",
        ];
        for path in paths {
            assert_eq!(
                is_ignored_path(path),
                tried_at_every_start(path),
                "{path:?}"
            );
        }
    }
}
