//! `SystemController`: public info, info, ping and endpoint info
//! (`Jellyfin.Api/Controllers/SystemController.cs`, values from
//! `SystemManager.GetSystemInfo`/`GetPublicSystemInfo`).

use std::path::Path;

use axum::extract::State;
use axum::http::Method;
use axum::response::Response;
use axum::routing;
use foxden_model::generated::objects::EndPointInfo;
use foxden_model::generated::objects::PublicSystemInfo;
use foxden_model::generated::objects::SystemInfo;

use crate::AddressSelector;
use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::ClientOrigin;
use crate::DefaultPolicy;
use crate::FirstTimeSetupOrDefault;
use crate::Negotiation;
use crate::NetworkInterface;
use crate::users::user_checks;

/// The System routes.
pub const SYSTEM_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/System/Info/Public",
        endpoint: |filter| routing::on(filter, public_system_info),
    },
    ApiRoute {
        method: Method::GET,
        path: "/System/Info",
        endpoint: |filter| routing::on(filter, system_info),
    },
    ApiRoute {
        method: Method::GET,
        path: "/System/Ping",
        endpoint: |filter| routing::on(filter, ping),
    },
    ApiRoute {
        method: Method::POST,
        path: "/System/Ping",
        endpoint: |filter| routing::on(filter, ping),
    },
    ApiRoute {
        method: Method::GET,
        path: "/System/Endpoint",
        endpoint: |filter| routing::on(filter, endpoint_info),
    },
];

/// `GET /System/Info/Public` (anonymous).
async fn public_system_info(
    State(state): State<AppState>,
    origin: ClientOrigin,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    negotiation.json(&public_info(&state, &origin))
}

/// `GET /System/Info` (`FirstTimeSetupOrIgnoreParentalControl`). The
/// server's folders are shown to administrators and during the setup
/// wizard only (Jellyfin shows them to every user).
async fn system_info(
    authorized: Authorized<FirstTimeSetupOrDefault>,
    State(state): State<AppState>,
    origin: ClientOrigin,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let mut info = full_info(&state, &origin);
    let in_setup = !state.config.server().is_startup_wizard_completed;
    let admin = authorized
        .auth
        .principal()
        .is_some_and(user_checks::is_admin);
    if !in_setup && !admin {
        for path in [
            &mut info.cache_path,
            &mut info.internal_metadata_path,
            &mut info.items_by_name_path,
            &mut info.log_path,
            &mut info.program_data_path,
            &mut info.transcoding_temp_path,
            &mut info.web_path,
        ] {
            *path = None;
        }
    }
    negotiation.json(&info)
}

/// `GET`/`POST /System/Ping`: the product name (anonymous).
async fn ping(
    State(state): State<AppState>,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    negotiation.string(&state.identity.name)
}

/// `GET /System/Endpoint` (`[Authorize]`).
async fn endpoint_info(
    _: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    origin: ClientOrigin,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    negotiation.json(&EndPointInfo {
        is_local: origin.is_local_connection,
        is_in_network: state.is_in_local_network(origin.remote_ip),
    })
}

/// `ApplicationHost.FriendlyName`: the configured server name, else the
/// machine name.
pub(crate) fn server_name(state: &AppState) -> String {
    let configured = &state.config.server().server_name;
    if configured.is_empty() {
        state.environment.machine_name.clone()
    } else {
        configured.clone()
    }
}

/// `GetSmartApiUrl(Request)` for this client.
fn local_address(state: &AppState, origin: &ClientOrigin) -> String {
    let network = state.config.network();
    let interfaces = NetworkInterface::host_interfaces(network.enable_i_pv4, network.enable_i_pv6);
    let selector = AddressSelector::new(
        &network,
        interfaces,
        state.environment.published_server_url.as_deref(),
    )
    .with_listen_port(state.environment.listen_port);
    selector.smart_api_url(origin)
}

fn public_info(state: &AppState, origin: &ClientOrigin) -> PublicSystemInfo {
    PublicSystemInfo {
        id: Some(state.identity.id.clone()),
        local_address: Some(local_address(state, origin)),
        operating_system: Some(String::new()),
        product_name: Some(state.identity.name.clone()),
        server_name: Some(server_name(state)),
        startup_wizard_completed: Some(state.config.server().is_startup_wizard_completed),
        version: Some(state.identity.version.clone()),
    }
}

/// An absolute path as text (Jellyfin reports full paths).
fn full_path(path: &Path) -> String {
    std::path::absolute(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .display()
        .to_string()
}

fn full_info(state: &AppState, origin: &ClientOrigin) -> SystemInfo {
    let server = state.config.server();
    let paths = &state.environment.paths;
    // The folders in use: `MetadataPath` is not (metadata always goes to
    // `<data>/metadata`, ADR 0070), `TranscodingTempPath` is
    // (`GetTranscodePath`).
    let metadata = full_path(&paths.metadata_dir());
    let public = public_info(state, origin);
    SystemInfo {
        cache_path: Some(full_path(&paths.cache_dir)),
        can_launch_web_browser: false,
        can_self_restart: true,
        cast_receiver_applications: Some(server.cast_receiver_applications.clone()),
        completed_installations: Some(Vec::new()),
        encoder_location: Some("System".to_owned()),
        has_pending_restart: false,
        has_update_available: false,
        id: public.id,
        internal_metadata_path: Some(metadata.clone()),
        is_shutting_down: state.environment.shutdown.is_cancelled(),
        items_by_name_path: Some(metadata),
        local_address: public.local_address,
        log_path: Some(full_path(&paths.log_dir)),
        operating_system: public.operating_system,
        operating_system_display_name: Some(String::new()),
        package_name: state.environment.package_name.clone(),
        product_name: public.product_name,
        program_data_path: Some(full_path(&paths.data_dir)),
        server_name: public.server_name,
        startup_wizard_completed: public.startup_wizard_completed,
        supports_library_monitor: true,
        system_architecture: Some("X64".to_owned()),
        transcoding_temp_path: Some(full_path(&state.transcode_folder())),
        version: public.version,
        web_path: Some(full_path(&paths.web_dir)),
        web_socket_port_number: state.config.network().internal_http_port,
    }
}
