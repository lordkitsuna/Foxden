//! The HTTP layer: routing, extractors, authorization, errors and responses.

pub mod api_error;
pub mod api_route;
pub mod api_router;
pub mod authorized;
pub mod browser_site;
pub mod client_origin;
pub mod file_response;
pub mod foxden_openapi;
pub mod json_body;
pub mod json_overlay;
pub mod negotiation;
pub mod policy;
pub mod query_params;
pub mod remote_access;
pub mod request_auth;
pub mod request_credentials;
pub mod response_time;
pub mod route_paths;
