//! `ApiClient`: the API router called in process (ADR 0032). Pages read
//! what any client reads, with the browser's token and request
//! extensions (its client origin), and decode `jf-model` DTOs.

use axum::Router;
use axum::body::Body;
use axum::body::Bytes;
use axum::http::Method;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::caller::Caller;

/// The largest API answer a page reads.
const MAX_BODY_BYTES: usize = 32 * 1024 * 1024;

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

    /// `DELETE path`, the answer ignored.
    pub async fn delete(&self, caller: &Caller, path: &str) -> Result<(), ApiFailure> {
        self.send(caller, Method::DELETE, path, Body::empty())
            .await?;
        Ok(())
    }

    async fn send(
        &self,
        caller: &Caller,
        method: Method,
        uri: &str,
        body: Body,
    ) -> Result<Bytes, ApiFailure> {
        use tower::ServiceExt;

        let mut request = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::AUTHORIZATION, caller.authorization())
            .header(header::CONTENT_TYPE, "application/json")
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
        if !status.is_success() {
            return Err(ApiFailure::Status(status));
        }
        axum::body::to_bytes(response.into_body(), MAX_BODY_BYTES)
            .await
            .map_err(|error| ApiFailure::Body(error.to_string()))
    }
}
