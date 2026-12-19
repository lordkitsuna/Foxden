//! `ApiRoute`: one row of a router's route table. The table is the single
//! source for the axum router, case-insensitive path matching, the
//! spec-membership test and `docs/api-coverage.md`.

use axum::http::Method;
use axum::routing::MethodFilter;
use axum::routing::MethodRouter;

use crate::AppState;

/// One API operation: method, path template (axum `{param}` syntax, as in
/// the OpenAPI spec) and the handler.
/// Generic over the router state only so tests can use `()`.
#[derive(Debug, Clone)]
pub struct ApiRoute<S = AppState> {
    pub method: Method,
    pub path: &'static str,
    /// Builds the handler for `method` (e.g. `|filter| on(filter, ping)`).
    pub endpoint: fn(MethodFilter) -> MethodRouter<S>,
}

impl<S> ApiRoute<S> {
    /// A row, for tables of many short rows.
    #[must_use]
    pub const fn new(
        method: Method,
        path: &'static str,
        endpoint: fn(MethodFilter) -> MethodRouter<S>,
    ) -> Self {
        Self {
            method,
            path,
            endpoint,
        }
    }

    /// The path axum mounts: a segment of several parameters
    /// (`{segmentId}.{container}`) or of a parameter and a fixed suffix
    /// (`{index}.jpg`), which axum cannot match, becomes one parameter
    /// named after the whole segment (`{segmentId.container}`,
    /// `{index.jpg}`); the handler splits it (`dotted_parameter`).
    #[must_use]
    pub fn mount_path(&self) -> String {
        Self::mount_path_of(self.path)
    }

    /// [`Self::mount_path`] of the template `path`.
    #[must_use]
    pub fn mount_path_of(path: &str) -> String {
        let mut segments = Vec::new();
        for segment in path.split('/') {
            let several = segment.ends_with('}') && segment.matches('{').count() > 1;
            let suffixed = !segment.ends_with('}');
            if segment.starts_with('{') && (several || suffixed) {
                segments.push(format!("{{{}}}", segment.replace(['{', '}'], "")));
            } else {
                segments.push(segment.to_owned());
            }
        }
        segments.join("/")
    }

    /// The axum method router for this row.
    ///
    /// # Panics
    /// The method has no axum `MethodFilter` (only standard methods are
    /// used in route tables).
    pub fn method_router(&self) -> MethodRouter<S> {
        let filter = MethodFilter::try_from(self.method.clone())
            .expect("route tables use standard HTTP methods");
        (self.endpoint)(filter)
    }
}

/// The values of a segment mounted as one parameter (see
/// [`ApiRoute::mount_path`]) of the form `{first}.{second}`: split at the
/// last dot, as ASP.NET matches complex segments from the right.
#[must_use]
pub fn dotted_parameter(value: &str) -> Option<DottedParameter<'_>> {
    let (first, second) = value.rsplit_once('.')?;
    (!first.is_empty() && !second.is_empty()).then_some(DottedParameter { first, second })
}

/// The two values of a `{first}.{second}` segment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DottedParameter<'value> {
    pub first: &'value str,
    pub second: &'value str,
}

#[cfg(test)]
mod tests {
    use axum::http::Method;
    use axum::routing::on;

    use super::ApiRoute;
    use super::DottedParameter;

    async fn none() {}

    #[test]
    fn dotted_segments_mount_as_one_parameter() {
        let route: ApiRoute<()> = ApiRoute {
            method: Method::GET,
            path: "/Videos/{itemId}/hls1/{playlistId}/{segmentId}.{container}",
            endpoint: |filter| on(filter, none),
        };
        assert_eq!(
            route.mount_path(),
            "/Videos/{itemId}/hls1/{playlistId}/{segmentId.container}"
        );
        let suffixed: ApiRoute<()> = ApiRoute {
            method: Method::GET,
            path: "/Videos/{itemId}/Trickplay/{width}/{index}.jpg",
            endpoint: |filter| on(filter, none),
        };
        assert_eq!(
            suffixed.mount_path(),
            "/Videos/{itemId}/Trickplay/{width}/{index.jpg}"
        );
        assert_eq!(
            super::dotted_parameter("-1.mp4"),
            Some(DottedParameter {
                first: "-1",
                second: "mp4"
            })
        );
        assert_eq!(
            super::dotted_parameter("a.b.ts").map(|parts| parts.first),
            Some("a.b")
        );
        assert_eq!(super::dotted_parameter("7"), None, "no dot: no match");
        assert_eq!(super::dotted_parameter(".ts"), None, "empty segment id");
    }
}
