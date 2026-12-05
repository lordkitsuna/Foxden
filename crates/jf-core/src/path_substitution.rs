//! Path substitution (`PathExtensions.TryReplaceSubPath`): the server's
//! `PathSubstitutions` show clients another path for a media folder.

use crate::ordinal_ignore_case;

/// `path` with the folder `from` replaced by `to`, or `None` when `path`
/// is not inside `from` (ignoring case) or a value is empty. Both paths
/// use `from`'s separator: `/` if it has one, else `\`.
#[must_use]
pub fn replace_sub_path(path: &str, from: &str, to: &str) -> Option<String> {
    if path.is_empty() || from.is_empty() || to.is_empty() || from.len() > path.len() {
        return None;
    }
    let separator = if from.contains('/') { '/' } else { '\\' };
    let from = normalize(from, separator);
    let path = normalize(path, separator);
    let from_ends_with_separator = from.ends_with(separator);
    let prefix = path.get(..from.len())?;
    if !ordinal_ignore_case::eq(prefix, &from) {
        return None;
    }
    let rest = &path[from.len()..];
    if !rest.is_empty() && !from_ends_with_separator && !rest.starts_with(separator) {
        return None;
    }
    // Keep the separator that starts the rest of the path.
    let rest_start = if from_ends_with_separator {
        from.len() - separator.len_utf8()
    } else {
        from.len()
    };
    let to = to.trim_end_matches(separator);
    Some(format!("{to}{}", &path[rest_start..]))
}

/// `path` with every separator turned into `separator`.
fn normalize(path: &str, separator: char) -> String {
    let other = if separator == '/' { '\\' } else { '/' };
    path.replace(other, &separator.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_are_replaced_whole() {
        let replace = |path, from, to| replace_sub_path(path, from, to);
        assert_eq!(
            replace("/media/movies/Heat.mkv", "/media", "//nas/share").as_deref(),
            Some("//nas/share/movies/Heat.mkv")
        );
        assert_eq!(
            replace("/media/movies/Heat.mkv", "/MEDIA/", "smb://nas/").as_deref(),
            Some("smb://nas/movies/Heat.mkv"),
            "ignoring case, trailing separators"
        );
        assert_eq!(
            replace("/mediaset/Heat.mkv", "/media", "/x"),
            None,
            "a folder that only shares a prefix"
        );
        assert_eq!(replace("/media", "/media", "/x").as_deref(), Some("/x"));
        assert_eq!(
            replace("D:\\Media\\Heat.mkv", "d:\\media", "\\\\nas\\media").as_deref(),
            Some("\\\\nas\\media\\Heat.mkv"),
            "Windows paths"
        );
        assert_eq!(replace("/a", "/media", "/x"), None, "shorter path");
        assert_eq!(replace("/media/a", "", "/x"), None, "empty from");
    }
}
