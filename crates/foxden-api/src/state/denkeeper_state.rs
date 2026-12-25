//! `DenkeeperState`: the part of [`AppState`](crate::AppState) for the
//! Denkeeper connection (ADR 0081).

use std::sync::Arc;

use foxden_providers::DenkeeperEpisodes;

/// What every Denkeeper request shares.
#[derive(Debug, Clone)]
pub struct DenkeeperState {
    /// The HTTP client (the rustpiped links' pool).
    pub http: reqwest::Client,
    /// What Denkeeper said lately about seasons and series.
    pub episodes: Arc<DenkeeperEpisodes>,
}

impl DenkeeperState {
    #[must_use]
    pub fn new(http: reqwest::Client) -> Self {
        Self {
            http,
            episodes: Arc::new(DenkeeperEpisodes::default()),
        }
    }
}
