//! `ApiError`: how handlers fail, rendered the way Jellyfin renders it.
//!
//! - Unexpected failures: `ExceptionMiddleware` — the status from the
//!   exception type and a plain-text body, `Error processing request.`
//! - Controller results such as `NotFound()`/`Forbid()`: ASP.NET's
//!   `ProblemDetails` JSON (`application/problem+json`).

use axum::http::HeaderValue;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::IntoResponse;
use axum::response::Response;
use serde::Serialize;
use uuid::Uuid;

/// A failed request.
#[derive(Debug)]
pub enum ApiError {
    /// An unexpected failure (Jellyfin's exception path); logged, 500.
    Internal(String),
    /// A failure Jellyfin reports through an exception type with this status
    /// (e.g. `ArgumentException` → 400, `ResourceNotFoundException` → 404).
    Exception(StatusCode),
    /// A controller status result (`NotFound()`, `BadRequest()`, ...).
    Status(StatusCode),
    /// MVC's automatic 400 for invalid model state (`[ApiController]`):
    /// field name → messages, e.g. `name` → "The name field is required.".
    Validation(Vec<(String, Vec<String>)>),
    /// An authentication challenge (401) or forbid (403): the status only,
    /// as ASP.NET's default `AuthenticationHandler` writes it.
    Bare(StatusCode),
    /// Too many failed logins from this address (ours; Jellyfin has no
    /// rate limit): 429 with `Retry-After` in seconds.
    TooManyRequests { retry_after_seconds: i64 },
}

/// ASP.NET's `ProblemDetails` for a bare status result.
#[derive(Debug, Serialize)]
struct ProblemDetails {
    #[serde(rename = "type")]
    kind: &'static str,
    title: &'static str,
    status: u16,
    #[serde(rename = "traceId")]
    trace_id: String,
}

/// The RFC 9110 section ASP.NET links for a status, and its title.
fn problem_type(status: StatusCode) -> Option<(&'static str, &'static str)> {
    let link = match status.as_u16() {
        400 => (
            "https://tools.ietf.org/html/rfc9110#section-15.5.1",
            "Bad Request",
        ),
        401 => (
            "https://tools.ietf.org/html/rfc9110#section-15.5.2",
            "Unauthorized",
        ),
        403 => (
            "https://tools.ietf.org/html/rfc9110#section-15.5.4",
            "Forbidden",
        ),
        404 => (
            "https://tools.ietf.org/html/rfc9110#section-15.5.5",
            "Not Found",
        ),
        405 => (
            "https://tools.ietf.org/html/rfc9110#section-15.5.6",
            "Method Not Allowed",
        ),
        406 => (
            "https://tools.ietf.org/html/rfc9110#section-15.5.7",
            "Not Acceptable",
        ),
        408 => (
            "https://tools.ietf.org/html/rfc9110#section-15.5.9",
            "Request Timeout",
        ),
        409 => (
            "https://tools.ietf.org/html/rfc9110#section-15.5.10",
            "Conflict",
        ),
        412 => (
            "https://tools.ietf.org/html/rfc9110#section-15.5.13",
            "Precondition Failed",
        ),
        415 => (
            "https://tools.ietf.org/html/rfc9110#section-15.5.16",
            "Unsupported Media Type",
        ),
        422 => (
            "https://tools.ietf.org/html/rfc9110#section-15.5.21",
            "Unprocessable Entity",
        ),
        426 => (
            "https://tools.ietf.org/html/rfc9110#section-15.5.22",
            "Upgrade Required",
        ),
        500 => (
            "https://tools.ietf.org/html/rfc9110#section-15.6.1",
            "An error occurred while processing your request.",
        ),
        _ => return None,
    };
    Some(link)
}

/// A W3C trace id as ASP.NET prints it: `00-<32 hex>-<16 hex>-00`.
fn trace_id() -> String {
    let trace = Uuid::new_v4().simple().to_string();
    let span = &Uuid::new_v4().simple().to_string()[..16];
    format!("00-{trace}-{span}-00")
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        match self {
            Self::Internal(message) => {
                tracing::error!(%message, "error processing request");
                plain_error(StatusCode::INTERNAL_SERVER_ERROR)
            }
            Self::Exception(status) => plain_error(status),
            Self::Bare(status) => status.into_response(),
            Self::TooManyRequests {
                retry_after_seconds,
            } => (
                StatusCode::TOO_MANY_REQUESTS,
                [
                    (header::CONTENT_TYPE, "text/plain".to_owned()),
                    (header::RETRY_AFTER, retry_after_seconds.max(1).to_string()),
                ],
                "Too many failed login attempts. Try again later.",
            )
                .into_response(),
            Self::Validation(errors) => validation_problem(errors),
            Self::Status(status) => {
                let Some((kind, title)) = problem_type(status) else {
                    return status.into_response();
                };
                let body = ProblemDetails {
                    kind,
                    title,
                    status: status.as_u16(),
                    trace_id: trace_id(),
                };
                let mut response = (status, axum::Json(body)).into_response();
                response.headers_mut().insert(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("application/problem+json; charset=utf-8"),
                );
                response
            }
        }
    }
}

/// `ValidationProblemDetails` as MVC writes it: type, title, status,
/// errors, traceId; `application/problem+json; charset=utf-8`.
fn validation_problem(errors: Vec<(String, Vec<String>)>) -> Response {
    let (kind, _) = problem_type(StatusCode::BAD_REQUEST).unwrap_or(("", ""));
    let errors: serde_json::Map<String, serde_json::Value> = errors
        .into_iter()
        .map(|(field, messages)| (field, serde_json::Value::from(messages)))
        .collect();
    let body = serde_json::json!({
        "type": kind,
        "title": "One or more validation errors occurred.",
        "status": 400,
        "errors": errors,
        "traceId": trace_id(),
    });
    let mut response = (StatusCode::BAD_REQUEST, axum::Json(body)).into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/problem+json; charset=utf-8"),
    );
    response
}

/// `ExceptionMiddleware`'s production response.
fn plain_error(status: StatusCode) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "text/plain")],
        "Error processing request.",
    )
        .into_response()
}

/// MVC's binding error for a value that does not parse: a validation 400.
impl From<crate::QueryError> for ApiError {
    fn from(error: crate::QueryError) -> Self {
        let message = error.to_string();
        Self::Validation(vec![(error.name, vec![message])])
    }
}

impl From<foxden_db::Error> for ApiError {
    fn from(error: foxden_db::Error) -> Self {
        Self::Internal(error.to_string())
    }
}

/// The exception each library failure is in Jellyfin: `ArgumentException`
/// (400), `FileNotFoundException` (404).
impl From<foxden_library::LibraryError> for ApiError {
    fn from(error: foxden_library::LibraryError) -> Self {
        match error {
            foxden_library::LibraryError::InvalidArgument(_) => {
                Self::Exception(StatusCode::BAD_REQUEST)
            }
            foxden_library::LibraryError::NotFound(_) => Self::Exception(StatusCode::NOT_FOUND),
            foxden_library::LibraryError::Database(error) => Self::from(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use axum::body;

    use super::*;

    async fn parts(error: ApiError) -> (StatusCode, String, String) {
        let response = error.into_response();
        let status = response.status();
        let content_type = response.headers()[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .to_owned();
        let bytes = body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        (
            status,
            content_type,
            String::from_utf8(bytes.to_vec()).unwrap(),
        )
    }

    #[tokio::test]
    async fn exceptions_are_plain_text() {
        let (status, content_type, text) = parts(ApiError::Internal("boom".to_owned())).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(content_type, "text/plain");
        assert_eq!(text, "Error processing request.");
        let (status, _, _) = parts(ApiError::Exception(StatusCode::BAD_REQUEST)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn status_results_are_problem_details() {
        let (status, content_type, text) = parts(ApiError::Status(StatusCode::NOT_FOUND)).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(content_type, "application/problem+json; charset=utf-8");
        let json: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            json["type"],
            "https://tools.ietf.org/html/rfc9110#section-15.5.5"
        );
        assert_eq!(json["title"], "Not Found");
        assert_eq!(json["status"], 404);
        let trace = json["traceId"].as_str().unwrap();
        assert!(
            trace.starts_with("00-") && trace.ends_with("-00") && trace.len() == 55,
            "{trace}"
        );
    }
}
