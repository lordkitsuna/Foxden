//! `AppState`: what every handler can reach.

use std::net::IpAddr;
use std::sync::Arc;

use jf_auth::LoginThrottle;
use jf_core::LocalNetwork;
use jf_core::ServerIdentity;
use jf_db::Database;

use crate::ConfigStore;
use crate::QuickConnect;
use crate::ServerEnvironment;
use crate::SessionRegistry;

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
    /// The active sessions.
    pub sessions: Arc<SessionRegistry>,
    /// Pending and authorized QuickConnect requests.
    pub quick_connect: Arc<QuickConnect>,
    /// Failed logins per client address.
    pub login_throttle: Arc<LoginThrottle>,
}

impl AppState {
    /// State with no active sessions or QuickConnect requests.
    #[must_use]
    pub fn new(
        config: Arc<ConfigStore>,
        database: Database,
        identity: Arc<ServerIdentity>,
        environment: Arc<ServerEnvironment>,
    ) -> Self {
        Self {
            config,
            database,
            identity,
            environment,
            sessions: Arc::new(SessionRegistry::new()),
            quick_connect: Arc::new(QuickConnect::new()),
            login_throttle: Arc::new(LoginThrottle::new()),
        }
    }

    /// Jellyfin `NetworkManager.IsInLocalNetwork` with the current network
    /// configuration.
    #[must_use]
    pub fn is_in_local_network(&self, address: IpAddr) -> bool {
        let network = self.config.network();
        LocalNetwork::from_settings(
            &network.local_network_subnets,
            network.enable_i_pv4,
            network.enable_i_pv6,
        )
        .contains(address)
    }
}
