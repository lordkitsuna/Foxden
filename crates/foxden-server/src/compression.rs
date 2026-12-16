//! `compression::layer`: response compression (P20.3, pulled forward in
//! P15.6c; Jellyfin's `UseResponseCompression`): Brotli, zstd or gzip,
//! as the client's `Accept-Encoding` allows, for text, JSON and the web
//! client's WebAssembly only.
//! Media bytes (video, audio, images other than SVG, subtitles in binary
//! formats) and partial answers are never compressed, and small answers
//! are not worth it.

use axum::http::Extensions;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::http::Version;
use axum::http::header;
use tower_http::CompressionLevel;
use tower_http::compression::CompressionLayer;

/// Answers shorter than this go out as they are.
const MIN_BYTES: u64 = 512;
/// The level for all three codecs, compressing as answers go out. The
/// libraries' defaults are tuned for files compressed once: Brotli's is
/// 11, which on a 2 MB JSON answer took 934 ms against 16 ms at 5, for an
/// answer 18 % smaller (zstd 5: 11 ms).
const LEVEL: i32 = 5;

/// The compression layer with its predicate.
pub type Layer = CompressionLayer<fn(StatusCode, Version, &HeaderMap, &Extensions) -> bool>;

/// The layer for the whole server.
pub fn layer() -> Layer {
    CompressionLayer::new()
        .quality(CompressionLevel::Precise(LEVEL))
        .br(true)
        .zstd(true)
        .gzip(true)
        .compress_when(should_compress as fn(StatusCode, Version, &HeaderMap, &Extensions) -> bool)
}

/// Text-like answers of a useful size, not partial content.
fn should_compress(status: StatusCode, _: Version, headers: &HeaderMap, _: &Extensions) -> bool {
    if status == StatusCode::PARTIAL_CONTENT || headers.contains_key(header::CONTENT_ENCODING) {
        return false;
    }
    let small = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
        .is_some_and(|length| length < MIN_BYTES);
    if small {
        return false;
    }
    let Some(content_type) = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    let essence = content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    essence.starts_with("text/")
        || matches!(
            essence.as_str(),
            "application/json"
                | "application/javascript"
                | "application/xml"
                | "application/wasm"
                | "application/x-mpegurl"
                | "application/vnd.apple.mpegurl"
                | "image/svg+xml"
        )
        || essence.ends_with("+json")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(content_type: &str, length: Option<u64>) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(header::CONTENT_TYPE, content_type.parse().expect("valid"));
        if let Some(length) = length {
            headers.insert(header::CONTENT_LENGTH, length.into());
        }
        headers
    }

    fn compresses(status: StatusCode, headers: &HeaderMap) -> bool {
        should_compress(status, Version::HTTP_11, headers, &Extensions::new())
    }

    #[test]
    fn only_text_of_some_size() {
        let ok = StatusCode::OK;
        assert!(compresses(
            ok,
            &headers("application/json; charset=utf-8", Some(5000))
        ));
        assert!(
            compresses(ok, &headers("text/html; charset=utf-8", None)),
            "streamed pages"
        );
        assert!(
            compresses(ok, &headers("application/vnd.apple.mpegurl", Some(4000))),
            "playlists"
        );
        assert!(
            !compresses(ok, &headers("video/mp4", Some(10_000_000))),
            "never media"
        );
        assert!(!compresses(ok, &headers("image/webp", Some(40_000))));
        assert!(
            !compresses(ok, &headers("application/json", Some(100))),
            "too small"
        );
        assert!(!compresses(
            StatusCode::PARTIAL_CONTENT,
            &headers("text/plain", Some(9000))
        ));
    }
}
