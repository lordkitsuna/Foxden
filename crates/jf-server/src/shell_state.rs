//! `ShellState`: what the request-shaping middleware needs.

use std::sync::Arc;

use jf_api::AppState;
use jf_api::RoutePaths;

use crate::proxy_cache::ProxyCache;

/// API state plus the route templates for case-insensitive matching.
#[derive(Debug, Clone)]
pub struct ShellState {
    pub app: AppState,
    pub route_paths: Arc<RoutePaths>,
    pub proxies: Arc<ProxyCache>,
}
