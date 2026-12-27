//! `RoutePaths`: case-insensitive matching of request paths against the
//! router's path templates (ASP.NET routing ignores case; axum's does not).
//! Templates are grouped by their segment count and first literal, so a
//! request is compared with the few that could match, not all of them
//! (2026-12-25 audit, P5#12).

use std::collections::HashMap;

/// A path template split into segments (`{name}` segments are parameters).
#[derive(Debug, Clone)]
struct Template {
    segments: Vec<Segment>,
}

#[derive(Debug, Clone)]
enum Segment {
    Literal(String),
    Parameter,
    /// A literal start and a parameter (`Stream.{routeFormat}`).
    Prefixed(String),
    /// A parameter and a literal end (`{index}.jpg`).
    Suffixed(String),
}

/// Which templates a path may match: its segment count, and its first
/// segment lowercased (`None` for templates starting with a parameter).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct GroupKey {
    segments: usize,
    first: Option<String>,
}

/// The router's templates, for rewriting a request path to the template's
/// casing before axum matches it.
#[derive(Debug, Clone, Default)]
pub struct RoutePaths {
    groups: HashMap<GroupKey, Vec<Template>>,
}

impl RoutePaths {
    /// Templates in axum syntax (`/Users/{userId}/Items`).
    #[must_use]
    pub fn new<'a>(templates: impl IntoIterator<Item = &'a str>) -> Self {
        let mut groups: HashMap<GroupKey, Vec<Template>> = HashMap::new();
        for template in templates {
            let mut segments = Vec::new();
            for segment in template.trim_start_matches('/').split('/') {
                if segment.starts_with('{') && segment.ends_with('}') {
                    segments.push(Segment::Parameter);
                } else if let Some((prefix, rest)) = segment.split_once('{')
                    && rest.ends_with('}')
                    && !rest.contains('{')
                {
                    segments.push(Segment::Prefixed(prefix.to_owned()));
                } else if let Some(rest) = segment.strip_prefix('{')
                    && let Some((_name, suffix)) = rest.split_once('}')
                    && !suffix.is_empty()
                    && !suffix.contains(['{', '}'])
                {
                    segments.push(Segment::Suffixed(suffix.to_owned()));
                } else {
                    segments.push(Segment::Literal(segment.to_owned()));
                }
            }
            let first = match segments.first() {
                Some(Segment::Literal(literal)) => Some(literal.to_ascii_lowercase()),
                _ => None,
            };
            let key = GroupKey {
                segments: segments.len(),
                first,
            };
            groups.entry(key).or_default().push(Template { segments });
        }
        Self { groups }
    }

    /// `path` with its literal segments in the casing of the template it
    /// routes to, or `None` when no rewrite is needed (no template matches,
    /// or the path already has that casing). Like ASP.NET routing, a
    /// template with more literal segments wins over one with parameters.
    #[must_use]
    pub fn canonicalize(&self, path: &str) -> Option<String> {
        self.routed(path).filter(|canonical| canonical != path)
    }

    /// Whether `path` routes to an API template, in any casing.
    #[must_use]
    pub fn is_api_route(&self, path: &str) -> bool {
        self.routed(path).is_some()
    }

    /// `path` in the casing of the template it routes to (see
    /// `canonicalize`), `None` when none matches.
    fn routed(&self, path: &str) -> Option<String> {
        let segments: Vec<&str> = path.trim_start_matches('/').split('/').collect();
        let first = segments.first().map(|first| first.to_ascii_lowercase());
        let mut candidates = Vec::new();
        for first in [first, None] {
            let key = GroupKey {
                segments: segments.len(),
                first,
            };
            if let Some(group) = self.groups.get(&key) {
                candidates.extend(group);
            }
        }
        let mut best: Option<(usize, &Template)> = None;
        for template in candidates {
            let mut literals = 0;
            let mut matches = true;
            for (expected, actual) in template.segments.iter().zip(&segments) {
                let literal_match = match expected {
                    Segment::Literal(literal) => literal.eq_ignore_ascii_case(actual),
                    Segment::Prefixed(prefix) => {
                        actual.len() > prefix.len()
                            && actual
                                .get(..prefix.len())
                                .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
                    }
                    Segment::Suffixed(suffix) => {
                        actual.len() > suffix.len()
                            && actual
                                .get(actual.len() - suffix.len()..)
                                .is_some_and(|end| end.eq_ignore_ascii_case(suffix))
                    }
                    Segment::Parameter => continue,
                };
                if !literal_match {
                    matches = false;
                    break;
                }
                literals += 1;
            }
            if matches && best.is_none_or(|(most, _)| literals > most) {
                best = Some((literals, template));
            }
        }
        let (_, template) = best?;
        Some(rewrite(template, &segments))
    }
}

fn rewrite(template: &Template, segments: &[&str]) -> String {
    let mut path = String::new();
    for (expected, actual) in template.segments.iter().zip(segments) {
        path.push('/');
        match expected {
            Segment::Literal(literal) => path.push_str(literal),
            Segment::Parameter => path.push_str(actual),
            Segment::Prefixed(prefix) => {
                path.push_str(prefix);
                path.push_str(&actual[prefix.len()..]);
            }
            Segment::Suffixed(suffix) => {
                path.push_str(&actual[..actual.len() - suffix.len()]);
                path.push_str(suffix);
            }
        }
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrites_literals_and_keeps_parameters() {
        let paths = RoutePaths::new(["/Users/{userId}/Items", "/System/Info/Public"]);
        assert_eq!(
            paths.canonicalize("/users/AbC/items").as_deref(),
            Some("/Users/AbC/Items")
        );
        assert_eq!(
            paths.canonicalize("/system/info/public").as_deref(),
            Some("/System/Info/Public")
        );
        assert_eq!(paths.canonicalize("/System/Info/Public"), None);
        assert_eq!(paths.canonicalize("/Nope"), None);
        assert_eq!(paths.canonicalize("/users/x"), None);
    }

    #[test]
    fn prefixed_parameters() {
        let paths = RoutePaths::new(["/Videos/{id}/Subtitles/{index}/Stream.{format}"]);
        assert_eq!(
            paths
                .canonicalize("/videos/AbC/subtitles/2/stream.VTT")
                .as_deref(),
            Some("/Videos/AbC/Subtitles/2/Stream.VTT"),
            "the prefix takes the template's casing, the value keeps its own"
        );
        assert_eq!(paths.canonicalize("/videos/a/subtitles/2/stream."), None);
        assert_eq!(paths.canonicalize("/videos/a/subtitles/2/strea"), None);
    }

    #[test]
    fn suffixed_parameters() {
        let paths = RoutePaths::new(["/Videos/{itemId}/Trickplay/{width}/{index}.jpg"]);
        assert_eq!(
            paths
                .canonicalize("/videos/AbC/trickplay/320/7.JPG")
                .as_deref(),
            Some("/Videos/AbC/Trickplay/320/7.jpg"),
            "the suffix takes the template's casing, the value keeps its own"
        );
        assert_eq!(
            paths.canonicalize("/Videos/AbC/Trickplay/320/7.jpg"),
            None,
            "already in the template's casing"
        );
        assert!(paths.is_api_route("/Videos/AbC/Trickplay/320/7.jpg"));
        assert_eq!(paths.canonicalize("/videos/a/trickplay/320/.jpg"), None);
        assert_eq!(paths.canonicalize("/videos/a/trickplay/320/7.png"), None);
    }

    #[test]
    fn literal_segments_win_over_parameters() {
        let paths = RoutePaths::new(["/Items/{itemId}", "/Items/Filters"]);
        assert_eq!(paths.canonicalize("/Items/Filters"), None);
        assert_eq!(
            paths.canonicalize("/items/filters").as_deref(),
            Some("/Items/Filters")
        );
        assert_eq!(
            paths.canonicalize("/items/abc").as_deref(),
            Some("/Items/abc")
        );
    }
}
