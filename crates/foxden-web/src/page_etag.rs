//! `page_etag`: a weak `ETag` on every page (a hash of its HTML), and 304
//! for a request that already has it (`If-None-Match`): pages are
//! `no-cache`, so the browser asks again each time, and an unchanged page
//! then costs a header instead of its HTML. Weak, because compression
//! (outside this layer) changes the bytes but not the page.

use axum::body::Body;
use axum::extract::Request;
use axum::http::HeaderValue;
use axum::http::Method;
use axum::http::StatusCode;
use axum::http::header;
use axum::middleware::Next;
use axum::response::IntoResponse;
use axum::response::Response;

use crate::asset;

/// The largest page hashed (larger ones go out without an ETag, as they
/// came).
const MAX_PAGE_BYTES: usize = 8 * 1024 * 1024;

/// The middleware.
pub async fn page_etag(request: Request, next: Next) -> Response {
    let is_get = request.method() == Method::GET;
    let known = request.headers().get(header::IF_NONE_MATCH).cloned();
    let response = next.run(request).await;
    let is_html = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("text/html"));
    if !is_get || response.status() != StatusCode::OK || !is_html {
        return response;
    }
    let (mut parts, body) = response.into_parts();
    let bytes = match read_page(body).await {
        Ok(Page::Whole(bytes)) => bytes,
        Ok(Page::TooLarge(body)) => return Response::from_parts(parts, body),
        Err(error) => {
            tracing::warn!(%error, "a page's body failed");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };
    let tag = format!("W/\"{:016x}\"", asset::fnv1a(&bytes));
    let Ok(value) = HeaderValue::from_str(&tag) else {
        return Response::from_parts(parts, Body::from(bytes));
    };
    let matches = known
        .as_ref()
        .and_then(|header| header.to_str().ok())
        .is_some_and(|header| header.split(',').any(|candidate| candidate.trim() == tag));
    parts.headers.insert(header::ETAG, value);
    if matches {
        let mut unchanged = Response::from_parts(parts, Body::empty());
        *unchanged.status_mut() = StatusCode::NOT_MODIFIED;
        unchanged.headers_mut().remove(header::CONTENT_LENGTH);
        unchanged.headers_mut().remove(header::CONTENT_TYPE);
        return unchanged;
    }
    Response::from_parts(parts, Body::from(bytes))
}

/// A page's body, read whole when it is small enough to hash.
enum Page {
    Whole(Vec<u8>),
    /// Past [`MAX_PAGE_BYTES`]: what was read, then the rest.
    TooLarge(Body),
}

async fn read_page(body: Body) -> Result<Page, axum::Error> {
    use futures_util::StreamExt;

    let mut stream = body.into_data_stream();
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next().await {
        bytes.extend_from_slice(&chunk?);
        if bytes.len() > MAX_PAGE_BYTES {
            let read = futures_util::stream::once(async move {
                Ok::<_, axum::Error>(axum::body::Bytes::from(bytes))
            });
            return Ok(Page::TooLarge(Body::from_stream(read.chain(stream))));
        }
    }
    Ok(Page::Whole(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn pages_past_the_limit_go_out_whole() {
        let large = "x".repeat(MAX_PAGE_BYTES + 10);
        let chunks = futures_util::stream::iter(
            large
                .as_bytes()
                .chunks(1 << 20)
                .map(|chunk| Ok::<_, axum::Error>(axum::body::Bytes::copy_from_slice(chunk)))
                .collect::<Vec<_>>(),
        );
        let Ok(Page::TooLarge(body)) = read_page(Body::from_stream(chunks)).await else {
            panic!("too large to hash");
        };
        let sent = axum::body::to_bytes(body, usize::MAX).await.expect("reads");
        assert_eq!(sent.len(), large.len(), "nothing lost");
        let Ok(Page::Whole(small)) = read_page(Body::from("<p>page</p>")).await else {
            panic!("hashed");
        };
        assert_eq!(small, b"<p>page</p>");
    }
}
