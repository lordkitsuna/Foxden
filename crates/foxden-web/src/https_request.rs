//! `HttpsRequest`: the mark foxden-server puts on a request that reached the
//! browser's side over HTTPS (directly, or as a trusted proxy said), so
//! the cookies set in its answer are `Secure`.

/// The request came over HTTPS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HttpsRequest;
