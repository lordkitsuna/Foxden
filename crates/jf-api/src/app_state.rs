//! `AppState`: what every handler can reach.

use std::sync::Arc;

use jf_core::ServerIdentity;
use jf_db::Database;

use crate::ConfigStore;
use crate::ServerEnvironment;

/// Shared server state, cheap to clone.
#[derive(Debug, Clone)]
pub struct AppState {
    /// Live server and network configuration.
    pub config: Arc<ConfigStore>,
    /// The migrated database pool.
    pub database: Database,
    /// The server's id, name and version.
    pub identity: Arc<ServerIdentity>,
    /// Paths and startup options.
    pub environment: Arc<ServerEnvironment>,
}
