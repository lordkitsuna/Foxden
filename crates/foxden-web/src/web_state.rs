//! `WebState`: what the page handlers share.

use std::sync::Arc;

use leptos::config::LeptosOptions;

use crate::api_client::ApiClient;

/// The page handlers' state.
#[derive(Clone)]
pub struct WebState {
    pub api: ApiClient,
    /// Where the hydration script finds the WASM package.
    pub options: Arc<LeptosOptions>,
    /// The package's version (`WasmPackage`), part of the service
    /// worker's.
    pub package_version: Arc<str>,
}
