//! `JsonBody<T>`: a JSON request body read with the server's rules.

use axum::body::Bytes;
use axum::extract::FromRequest;
use axum::extract::OptionalFromRequest;
use axum::extract::Request;
use axum::extract::rejection::BytesRejection;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::IntoResponse;
use axum::response::Response;
use serde::de::DeserializeOwned;
use thiserror::Error;
use tokio::task::JoinError;

use crate::ApiError;

/// A request body read by `foxden_model::lenient` (case-insensitive property
/// names, numbers from strings; docs/wire-format.md, "Request bodies").
///
/// The Content-Type must be JSON (`application/json`, `text/json`,
/// `application/*+json`; else 415). Handlers name the action parameter with
/// [`JsonBodyRejection::for_parameter`] to get MVC's validation errors.
///
/// The body is buffered under the route's limit (`api_router`), and one
/// longer than `BLOCKING_PARSE_FROM` is parsed on a blocking thread:
/// the lenient reader builds a `serde_json::Value` first, which takes
/// many times the body's size and the time to fill it.
#[derive(Debug, Clone, Default)]
pub struct JsonBody<T>(pub T);

/// Why a [`JsonBody`] could not be read.
#[derive(Debug, Error)]
pub enum JsonBodyRejection {
    /// The body could not be buffered (too large, connection error).
    #[error(transparent)]
    Body(#[from] BytesRejection),
    /// No JSON Content-Type: no input formatter can read the body (415).
    #[error("unsupported media type")]
    UnsupportedMediaType,
    /// `[FromBody]` requires a body.
    #[error("A non-empty request body is required.")]
    Empty,
    /// The body is not JSON or does not fit the type.
    #[error("invalid JSON body: {0}")]
    Invalid(#[source] serde_json::Error),
    /// The blocking parse did not finish (it panicked, or the runtime is
    /// shutting down).
    #[error("the body was not parsed: {0}")]
    Interrupted(#[source] JoinError),
}

/// The body length from which [`JsonBody`] parses on a blocking thread.
const BLOCKING_PARSE_FROM: usize = 256 * 1024;

impl JsonBodyRejection {
    /// The response MVC gives for the body parameter `parameter`: 415
    /// `ProblemDetails`, or a validation 400 with the body's error (under ""
    /// for a missing body, "$" for invalid JSON) and "The {parameter} field
    /// is required.". The JSON error text is serde's, not System.Text.Json's.
    #[must_use]
    pub fn for_parameter(self, parameter: &str) -> ApiError {
        let required = (
            parameter.to_owned(),
            vec![format!("The {parameter} field is required.")],
        );
        match self {
            // Too large (413) or cut off: the rejection's own status,
            // not a server error.
            Self::Body(rejection) => ApiError::Status(rejection.status()),
            Self::UnsupportedMediaType => ApiError::Status(StatusCode::UNSUPPORTED_MEDIA_TYPE),
            Self::Empty => {
                ApiError::Validation(vec![(String::new(), vec![self.to_string()]), required])
            }
            Self::Invalid(error) => {
                ApiError::Validation(vec![("$".to_owned(), vec![error.to_string()]), required])
            }
            Self::Interrupted(error) => ApiError::Internal(error.to_string()),
        }
    }
}

impl IntoResponse for JsonBodyRejection {
    fn into_response(self) -> Response {
        self.for_parameter("body").into_response()
    }
}

/// Whether the Content-Type is one `SystemTextJsonInputFormatter` reads.
fn is_json(headers: &HeaderMap) -> bool {
    let Some(value) = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    let media = value
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    media == "application/json"
        || media == "text/json"
        || (media.starts_with("application/") && media.ends_with("+json"))
}

/// `bytes` read leniently as `T`: on this worker when short, else on a
/// blocking thread.
async fn parse<T>(bytes: Bytes) -> Result<T, JsonBodyRejection>
where
    T: DeserializeOwned + Send + 'static,
{
    if bytes.len() <= BLOCKING_PARSE_FROM {
        return foxden_model::lenient::from_slice(&bytes).map_err(JsonBodyRejection::Invalid);
    }
    tokio::task::spawn_blocking(move || foxden_model::lenient::from_slice(&bytes))
        .await
        .map_err(JsonBodyRejection::Interrupted)?
        .map_err(JsonBodyRejection::Invalid)
}

impl<T, S> FromRequest<S> for JsonBody<T>
where
    T: DeserializeOwned + Send + 'static,
    S: Send + Sync,
{
    type Rejection = JsonBodyRejection;

    async fn from_request(request: Request, state: &S) -> Result<Self, Self::Rejection> {
        if !is_json(request.headers()) {
            return Err(JsonBodyRejection::UnsupportedMediaType);
        }
        let bytes = Bytes::from_request(request, state).await?;
        if bytes.is_empty() {
            return Err(JsonBodyRejection::Empty);
        }
        parse(bytes).await.map(Self)
    }
}

/// A nullable `[FromBody]` parameter (MVC allows an empty body then): no
/// body is `None`; a body is read as [`JsonBody`] reads it.
impl<T, S> OptionalFromRequest<S> for JsonBody<T>
where
    T: DeserializeOwned + Send + 'static,
    S: Send + Sync,
{
    type Rejection = JsonBodyRejection;

    async fn from_request(request: Request, state: &S) -> Result<Option<Self>, Self::Rejection> {
        let json = is_json(request.headers());
        let bytes = Bytes::from_request(request, state).await?;
        if bytes.is_empty() {
            return Ok(None);
        }
        if !json {
            return Err(JsonBodyRejection::UnsupportedMediaType);
        }
        parse(bytes).await.map(|value| Some(Self(value)))
    }
}

#[cfg(test)]
mod tests {
    use axum::Router;
    use axum::body::Body;
    use axum::routing::post;
    use foxden_model::generated::objects::ActivityLogEntry;
    use tower::ServiceExt;

    use super::*;

    async fn post_body(body: &'static str) -> (StatusCode, String) {
        async fn echo(JsonBody(entry): JsonBody<ActivityLogEntry>) -> String {
            format!("{}|{}", entry.name, entry.id)
        }
        let app = Router::new().route("/", post(echo));
        let request = Request::builder()
            .method("POST")
            .uri("/")
            .header("content-type", "application/json")
            .body(Body::from(body))
            .unwrap();
        let response = app.oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    #[tokio::test]
    async fn too_large_a_body_is_a_413() {
        async fn echo(JsonBody(entry): JsonBody<ActivityLogEntry>) -> String {
            entry.name
        }
        let app = Router::new()
            .route("/", post(echo))
            .layer(axum::extract::DefaultBodyLimit::max(16));
        let request = Request::builder()
            .method("POST")
            .uri("/")
            .header("content-type", "application/json")
            .body(Body::from(format!("{{\"Name\":\"{}\"}}", "x".repeat(64))))
            .unwrap();
        let response = app.oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
    }

    #[tokio::test]
    async fn long_bodies_are_parsed_off_the_worker() {
        async fn echo(JsonBody(entry): JsonBody<ActivityLogEntry>) -> String {
            format!("{}|{}", entry.name.len(), entry.id)
        }
        let name = "x".repeat(BLOCKING_PARSE_FROM);
        let app = Router::new()
            .route("/", post(echo))
            .layer(axum::extract::DefaultBodyLimit::max(
                2 * BLOCKING_PARSE_FROM,
            ));
        let request = Request::builder()
            .method("POST")
            .uri("/")
            .header("content-type", "application/json")
            .body(Body::from(format!(r#"{{"name":"{name}","ID":"42"}}"#)))
            .unwrap();
        let response = app.oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        assert_eq!(bytes, format!("{BLOCKING_PARSE_FROM}|42"));
    }

    #[tokio::test]
    async fn reads_bodies_leniently() {
        assert_eq!(
            post_body(r#"{"name":"login","ID":"42"}"#).await,
            (StatusCode::OK, "login|42".to_owned())
        );
    }

    #[tokio::test]
    async fn empty_and_invalid_bodies_are_bad_requests() {
        let (status, text) = post_body("").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let problem: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            problem["errors"][""][0],
            "A non-empty request body is required."
        );
        assert_eq!(problem["errors"]["body"][0], "The body field is required.");
        let (status, text) = post_body("{").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let problem: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert!(problem["errors"]["$"][0].is_string(), "{text}");
    }
}
