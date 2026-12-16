//! `ClientHost`: the host the browser reached, which foxden-server puts on a
//! request: the `Host` header, or `X-Forwarded-Host` from a trusted
//! proxy. Links shared with others (guest links) are built from it.

/// The browser's host (with its port, if any).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientHost(pub String);
