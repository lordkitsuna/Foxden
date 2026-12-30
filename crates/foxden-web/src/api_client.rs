//! `ApiClient`: the API router called in process (ADR 0032). Pages read
//! what any client reads, with the browser's token and request
//! extensions (its client origin), and decode `foxden-model` DTOs.

use axum::Router;
use axum::body::Body;
use axum::body::Bytes;
use axum::http::HeaderMap;
use axum::http::HeaderName;
use axum::http::Method;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::Response;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::caller::Caller;

/// The largest API answer a page reads.
const MAX_BODY_BYTES: usize = 32 * 1024 * 1024;

/// The browser's request headers [`ApiClient::get_streamed`] passes on:
/// those a file answer depends on (a resumed download's range).
const CONDITIONAL_HEADERS: [HeaderName; 6] = [
    header::RANGE,
    header::IF_RANGE,
    header::IF_MATCH,
    header::IF_NONE_MATCH,
    header::IF_MODIFIED_SINCE,
    header::IF_UNMODIFIED_SINCE,
];

/// Why an API call gave no usable answer.
#[derive(Debug, thiserror::Error)]
pub enum ApiFailure {
    /// No valid token (401).
    #[error("not signed in")]
    Unauthorized,
    /// Another error status.
    #[error("the server answered {0}")]
    Status(StatusCode),
    /// The answer was not the expected JSON.
    #[error("unexpected answer: {0}")]
    Decode(#[from] serde_json::Error),
    /// The body could not be read.
    #[error("cannot read the answer: {0}")]
    Body(String),
}

/// Calls the API router in process.
#[derive(Clone)]
pub struct ApiClient {
    router: Router,
}

impl ApiClient {
    /// A client over `router` (the API's routes, without the web client).
    pub fn new(router: Router) -> Self {
        Self { router }
    }

    /// `GET path_and_query`, decoded.
    pub async fn get<T: DeserializeOwned>(
        &self,
        caller: &Caller,
        path_and_query: &str,
    ) -> Result<T, ApiFailure> {
        let body = self
            .send(caller, Method::GET, path_and_query, Body::empty())
            .await?;
        Ok(serde_json::from_slice(&body)?)
    }

    /// `GET path_and_query`, the answer as text (a log file).
    pub async fn get_text(
        &self,
        caller: &Caller,
        path_and_query: &str,
    ) -> Result<String, ApiFailure> {
        let body = self
            .send(caller, Method::GET, path_and_query, Body::empty())
            .await?;
        Ok(String::from_utf8_lossy(&body).into_owned())
    }

    /// `POST path` with a JSON body, the answer decoded.
    pub async fn post<B: Serialize, T: DeserializeOwned>(
        &self,
        caller: &Caller,
        path: &str,
        body: &B,
    ) -> Result<T, ApiFailure> {
        let json = serde_json::to_vec(body)?;
        let answer = self
            .send(caller, Method::POST, path, Body::from(json))
            .await?;
        Ok(serde_json::from_slice(&answer)?)
    }

    /// `POST path` with a JSON body, the answer ignored.
    pub async fn post_ignoring_answer<B: Serialize>(
        &self,
        caller: &Caller,
        path: &str,
        body: &B,
    ) -> Result<(), ApiFailure> {
        let json = serde_json::to_vec(body)?;
        self.send(caller, Method::POST, path, Body::from(json))
            .await?;
        Ok(())
    }

    /// `POST path` without a body, the answer ignored.
    pub async fn post_empty(&self, caller: &Caller, path: &str) -> Result<(), ApiFailure> {
        self.send(caller, Method::POST, path, Body::empty()).await?;
        Ok(())
    }

    /// `POST path` with a JSON body: the answer decoded, or the problems
    /// a 400 `ValidationProblemDetails` lists (`Err` inside), for a form
    /// to show.
    pub async fn post_or_problems<B: Serialize, T: DeserializeOwned>(
        &self,
        caller: &Caller,
        path: &str,
        body: &B,
    ) -> Result<Result<T, Vec<String>>, ApiFailure> {
        let json = serde_json::to_vec(body)?;
        let (status, answer) = self
            .send_answer(caller, Outgoing::json(Method::POST, path), Body::from(json))
            .await?;
        if status == StatusCode::BAD_REQUEST {
            return Ok(Err(problems(&answer)));
        }
        if !status.is_success() {
            return Err(ApiFailure::Status(status));
        }
        Ok(Ok(serde_json::from_slice(&answer)?))
    }

    /// `POST path` with a JSON body: the problems a 400
    /// `ValidationProblemDetails` lists (`Err` inside), for a form to
    /// show, else the answer ignored (a settings save's 204).
    pub async fn post_checked<B: Serialize>(
        &self,
        caller: &Caller,
        path: &str,
        body: &B,
    ) -> Result<Result<(), Vec<String>>, ApiFailure> {
        let json = serde_json::to_vec(body)?;
        let (status, answer) = self
            .send_answer(caller, Outgoing::json(Method::POST, path), Body::from(json))
            .await?;
        if status == StatusCode::BAD_REQUEST {
            return Ok(Err(problems(&answer)));
        }
        if !status.is_success() {
            return Err(ApiFailure::Status(status));
        }
        Ok(Ok(()))
    }

    /// `DELETE path` with a JSON body: the problems of a 400 (`Err`
    /// inside), else the answer ignored.
    pub async fn delete_or_problems<B: Serialize>(
        &self,
        caller: &Caller,
        path: &str,
        body: &B,
    ) -> Result<Result<(), Vec<String>>, ApiFailure> {
        let json = serde_json::to_vec(body)?;
        let (status, answer) = self
            .send_answer(
                caller,
                Outgoing::json(Method::DELETE, path),
                Body::from(json),
            )
            .await?;
        if status == StatusCode::BAD_REQUEST {
            return Ok(Err(problems(&answer)));
        }
        if !status.is_success() {
            return Err(ApiFailure::Status(status));
        }
        Ok(Ok(()))
    }

    /// `DELETE path`, the answer decoded.
    pub async fn delete_answered<T: DeserializeOwned>(
        &self,
        caller: &Caller,
        path: &str,
    ) -> Result<T, ApiFailure> {
        let answer = self
            .send(caller, Method::DELETE, path, Body::empty())
            .await?;
        Ok(serde_json::from_slice(&answer)?)
    }

    /// `DELETE path`, the answer ignored.
    pub async fn delete(&self, caller: &Caller, path: &str) -> Result<(), ApiFailure> {
        self.send(caller, Method::DELETE, path, Body::empty())
            .await?;
        Ok(())
    }

    /// `POST path` with a text body of `content_type` (an image upload's
    /// base64), the answer ignored.
    pub async fn post_text(
        &self,
        caller: &Caller,
        path: &str,
        content_type: &str,
        body: String,
    ) -> Result<(), ApiFailure> {
        let request = Outgoing {
            method: Method::POST,
            uri: path,
            content_type,
        };
        let (status, _) = self.send_answer(caller, request, Body::from(body)).await?;
        if !status.is_success() {
            return Err(ApiFailure::Status(status));
        }
        Ok(())
    }

    /// `GET path_and_query` with the `CONDITIONAL_HEADERS` of the
    /// browser's request `headers` (ranges, cache validators): the API's
    /// answer whole and unread, for the browser (a file's bytes, its
    /// headers). 401 is [`ApiFailure::Unauthorized`].
    pub async fn get_streamed(
        &self,
        caller: &Caller,
        path_and_query: &str,
        headers: &HeaderMap,
    ) -> Result<Response, ApiFailure> {
        use tower::ServiceExt;

        let mut builder = Request::builder()
            .method(Method::GET)
            .uri(path_and_query)
            .header(header::AUTHORIZATION, caller.authorization());
        for name in CONDITIONAL_HEADERS {
            for value in headers.get_all(&name) {
                builder = builder.header(&name, value);
            }
        }
        let mut request = builder
            .body(Body::empty())
            .map_err(|error| ApiFailure::Body(error.to_string()))?;
        request.extensions_mut().extend(caller.extensions().clone());
        let response = match self.router.clone().oneshot(request).await {
            Ok(response) => response,
            Err(never) => match never {},
        };
        if response.status() == StatusCode::UNAUTHORIZED {
            return Err(ApiFailure::Unauthorized);
        }
        Ok(response)
    }

    async fn send(
        &self,
        caller: &Caller,
        method: Method,
        uri: &str,
        body: Body,
    ) -> Result<Bytes, ApiFailure> {
        let (status, answer) = self
            .send_answer(caller, Outgoing::json(method, uri), body)
            .await?;
        if !status.is_success() {
            return Err(ApiFailure::Status(status));
        }
        Ok(answer)
    }

    /// The answer's status and body, whatever the status (but 401).
    async fn send_answer(
        &self,
        caller: &Caller,
        outgoing: Outgoing<'_>,
        body: Body,
    ) -> Result<(StatusCode, Bytes), ApiFailure> {
        use tower::ServiceExt;

        let mut request = Request::builder()
            .method(outgoing.method)
            .uri(outgoing.uri)
            .header(header::AUTHORIZATION, caller.authorization())
            .header(header::CONTENT_TYPE, outgoing.content_type)
            .body(body)
            .map_err(|error| ApiFailure::Body(error.to_string()))?;
        request.extensions_mut().extend(caller.extensions().clone());
        let response = match self.router.clone().oneshot(request).await {
            Ok(response) => response,
            Err(never) => match never {},
        };
        let status = response.status();
        if status == StatusCode::UNAUTHORIZED {
            return Err(ApiFailure::Unauthorized);
        }
        let answer = axum::body::to_bytes(response.into_body(), MAX_BODY_BYTES)
            .await
            .map_err(|error| ApiFailure::Body(error.to_string()))?;
        Ok((status, answer))
    }
}

/// A request's method, target and body type.
struct Outgoing<'request> {
    method: Method,
    uri: &'request str,
    content_type: &'request str,
}

impl<'request> Outgoing<'request> {
    /// A request with a JSON body (or none).
    fn json(method: Method, uri: &'request str) -> Self {
        Self {
            method,
            uri,
            content_type: "application/json",
        }
    }
}

/// The messages of a `ValidationProblemDetails` (`errors`, each field's
/// list), or none.
fn problems(answer: &[u8]) -> Vec<String> {
    let details: Value = serde_json::from_slice(answer).unwrap_or_default();
    let mut messages = Vec::new();
    if let Some(errors) = details.get("errors").and_then(Value::as_object) {
        for field in errors.values() {
            for message in field.as_array().into_iter().flatten() {
                if let Some(message) = message.as_str() {
                    messages.push(message.to_owned());
                }
            }
        }
    }
    messages
}
