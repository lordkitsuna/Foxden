//! .NET's `Uri.MakeRelativeUri` for two paths on the same host, as
//! `BaseUrlRedirectionMiddleware` uses it to build its redirect target.

/// The relative reference from `from` to `to` (`Uri.PathDifference`,
/// case-sensitive as for http URIs).
#[must_use]
pub fn relative_path(from: &str, to: &str) -> String {
    let from = from.as_bytes();
    let to_bytes = to.as_bytes();
    let mut last_slash: Option<usize> = None;
    let mut index = 0;
    while index < from.len() && index < to_bytes.len() {
        if from[index] != to_bytes[index] {
            break;
        }
        if from[index] == b'/' {
            last_slash = Some(index);
        }
        index += 1;
    }
    if index == 0 {
        return to.to_owned();
    }
    if index == from.len() && index == to_bytes.len() {
        return String::new();
    }
    let mut relative = String::new();
    for byte in &from[index..] {
        if *byte == b'/' {
            relative.push_str("../");
        }
    }
    let rest_start = last_slash.map_or(0, |slash| slash + 1);
    if relative.is_empty() && to_bytes.len().checked_sub(1) == last_slash {
        return "./".to_owned();
    }
    relative.push_str(&to[rest_start..]);
    relative
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_dotnet_make_relative_uri() {
        assert_eq!(relative_path("/", "/web/"), "web/");
        assert_eq!(relative_path("/jf", "/jf/web/"), "jf/web/");
        assert_eq!(relative_path("/jf/", "/jf/web/"), "web/");
        assert_eq!(relative_path("/Users/x", "/jf/web/"), "../jf/web/");
        assert_eq!(relative_path("/a/b/c", "/jf/web/"), "../../jf/web/");
        assert_eq!(relative_path("/web/", "/web/"), "");
    }
}
