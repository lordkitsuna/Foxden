//! `RoutePaths`: case-insensitive matching of request paths against the
//! router's path templates (ASP.NET routing ignores case; axum's does not).

/// A path template split into segments (`{name}` segments are parameters).
#[derive(Debug, Clone)]
struct Template {
    segments: Vec<Segment>,
}

#[derive(Debug, Clone)]
enum Segment {
    Literal(String),
    Parameter,
}

/// The router's templates, for rewriting a request path to the template's
/// casing before axum matches it.
#[derive(Debug, Clone, Default)]
pub struct RoutePaths {
    templates: Vec<Template>,
}

impl RoutePaths {
    /// Templates in axum syntax (`/Users/{userId}/Items`).
    #[must_use]
    pub fn new<'a>(templates: impl IntoIterator<Item = &'a str>) -> Self {
        let mut parsed = Vec::new();
        for template in templates {
            let mut segments = Vec::new();
            for segment in template.trim_start_matches('/').split('/') {
                if segment.starts_with('{') && segment.ends_with('}') {
                    segments.push(Segment::Parameter);
                } else {
                    segments.push(Segment::Literal(segment.to_owned()));
                }
            }
            parsed.push(Template { segments });
        }
        Self { templates: parsed }
    }

    /// `path` with its literal segments in the casing of the template it
    /// routes to, or `None` when no rewrite is needed (no template matches,
    /// or the path already has that casing). Like ASP.NET routing, a
    /// template with more literal segments wins over one with parameters.
    #[must_use]
    pub fn canonicalize(&self, path: &str) -> Option<String> {
        let segments: Vec<&str> = path.trim_start_matches('/').split('/').collect();
        let mut best: Option<(usize, &Template)> = None;
        for template in &self.templates {
            if template.segments.len() != segments.len() {
                continue;
            }
            let mut literals = 0;
            let mut matches = true;
            for (expected, actual) in template.segments.iter().zip(&segments) {
                if let Segment::Literal(literal) = expected {
                    if !literal.eq_ignore_ascii_case(actual) {
                        matches = false;
                        break;
                    }
                    literals += 1;
                }
            }
            if matches && best.is_none_or(|(most, _)| literals > most) {
                best = Some((literals, template));
            }
        }
        let (_, template) = best?;
        let canonical = rewrite(template, &segments);
        (canonical != path).then_some(canonical)
    }
}

fn rewrite(template: &Template, segments: &[&str]) -> String {
    let mut path = String::new();
    for (expected, actual) in template.segments.iter().zip(segments) {
        path.push('/');
        match expected {
            Segment::Literal(literal) => path.push_str(literal),
            Segment::Parameter => path.push_str(actual),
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
