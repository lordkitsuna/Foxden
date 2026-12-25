//! `DenkeeperState`: the part of [`AppState`](crate::AppState) for the
//! Denkeeper connection (ADR 0081).

/// What every Denkeeper request shares.
#[derive(Debug, Clone)]
pub struct DenkeeperState {
    /// The HTTP client (the rustpiped links' pool).
    pub http: reqwest::Client,
}

impl DenkeeperState {
    #[must_use]
    pub const fn new(http: reqwest::Client) -> Self {
        Self { http }
    }
}
