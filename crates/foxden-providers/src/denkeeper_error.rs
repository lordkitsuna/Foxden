//! `DenkeeperError`: why a Denkeeper request failed (ADR 0081).

use thiserror::Error;

/// A failed Denkeeper request, by HTTP status.
#[derive(Debug, Clone, Error, PartialEq, Eq)]
pub enum DenkeeperError {
    /// 401: the key is wrong or was removed.
    #[error("Denkeeper does not accept the API key")]
    Unauthorized,
    /// 403: the key may not use this route (a limited key).
    #[error("the Denkeeper API key may not do this")]
    Forbidden,
    /// 404: no such series, episode or command.
    #[error("Denkeeper does not know it")]
    NotFound,
    /// 3xx: Denkeeper's address sends elsewhere. Redirects are not
    /// followed, as the key would go with them; the address to save is
    /// the one redirected to.
    #[error("Denkeeper answered with a redirect: enter the address it redirects to")]
    Redirected,
    /// Denkeeper could not be reached, the connection broke or the
    /// answer took too long.
    #[error("cannot reach Denkeeper: {0}")]
    Network(String),
    /// Another status, or a body that does not parse or is too large.
    #[error("unexpected answer from Denkeeper: {0}")]
    InvalidAnswer(String),
    /// The configured address or key cannot make a request.
    #[error("unusable Denkeeper address: {0}")]
    InvalidAddress(String),
}
