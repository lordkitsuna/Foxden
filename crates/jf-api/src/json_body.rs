//! `JsonBody<T>`: a JSON request body read with the server's rules.

use axum::body::Bytes;
use axum::extract::FromRequest;
use axum::extract::Request;
use axum::extract::rejection::BytesRejection;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use serde::de::DeserializeOwned;
use thiserror::Error;

/// A request body read by `jf_model::lenient` (case-insensitive property
/// names, numbers from strings; docs/wire-format.md, "Request bodies").
///
/// Content-Type is not checked yet, and errors are plain-text 400s until
/// Phase 4 maps them to `ProblemDetails` like the server.
#[derive(Debug, Clone, Default)]
pub struct JsonBody<T>(pub T);

/// Why a [`JsonBody`] could not be read.
#[derive(Debug, Error)]
pub enum JsonBodyRejection {
    /// The body could not be buffered (too large, connection error).
    #[error(transparent)]
    Body(#[from] BytesRejection),
    /// `[FromBody]` requires a body.
    #[error("A non-empty request body is required.")]
    Empty,
    /// The body is not JSON or does not fit the type.
    #[error("invalid JSON body: {0}")]
    Invalid(#[source] serde_json::Error),
}

impl IntoResponse for JsonBodyRejection {
    fn into_response(self) -> Response {
        match self {
            Self::Body(rejection) => rejection.into_response(),
            Self::Empty | Self::Invalid(_) => {
                (StatusCode::BAD_REQUEST, self.to_string()).into_response()
            }
        }
    }
}

impl<T, S> FromRequest<S> for JsonBody<T>
where
    T: DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = JsonBodyRejection;

    async fn from_request(request: Request, state: &S) -> Result<Self, Self::Rejection> {
        let bytes = Bytes::from_request(request, state).await?;
        if bytes.is_empty() {
            return Err(JsonBodyRejection::Empty);
        }
        jf_model::lenient::from_slice(&bytes)
            .map(Self)
            .map_err(JsonBodyRejection::Invalid)
    }
}

#[cfg(test)]
mod tests {
    use axum::Router;
    use axum::body::Body;
    use axum::routing::post;
    use jf_model::generated::objects::ActivityLogEntry;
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
        assert_eq!(text, "A non-empty request body is required.");
        let (status, text) = post_body("{").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(text.starts_with("invalid JSON body"), "{text}");
    }
}
