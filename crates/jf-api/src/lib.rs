//! Axum routers, extractors and error mapping (L4).

mod api_error;
mod api_route;
mod api_router;
mod app_state;
mod client_origin;
pub mod config_defaults;
mod config_store;
mod json_body;
mod query_params;
mod request_credentials;
mod route_paths;

pub use api_error::ApiError;
pub use api_route::ApiRoute;
pub use api_router::ROUTE_TABLES;
pub use api_router::api_route_paths;
pub use api_router::api_router;
pub use api_router::api_routes;
pub use app_state::AppState;
pub use client_origin::ClientOrigin;
pub use config_store::ConfigError;
pub use config_store::ConfigStore;
pub use json_body::JsonBody;
pub use json_body::JsonBodyRejection;
pub use query_params::QueryError;
pub use query_params::QueryParams;
pub use request_credentials::request_credentials;
pub use route_paths::RoutePaths;
